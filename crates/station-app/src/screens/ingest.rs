//! The paste screen: a project, a box that grows, a browser-native paste
//! button, and the queued job's progress — which the server keeps, so this
//! screen can leave and come back to the same paste.

use leptos::prelude::*;

use crate::api::{self, Job, Project};
use crate::app::Screen;
use crate::screens::Header;
use crate::settings::Settings;
use crate::timer::sleep_ms;

/// The key a running job's id is remembered under, so a reload or a return to
/// this screen rejoins the paste instead of losing it.
const JOB_KEY: &str = "flashcard-station:job";

/// The key the chosen project is remembered under: the dropdown should come
/// back the way it was left, not jump to the most recently fed project.
const PROJECT_KEY: &str = "flashcard-station:project";

/// One line the chat log shows: a phase passing, or the report at the end.
#[derive(Clone, Debug, PartialEq)]
enum LogLine {
    Phase(String),
    Report(String),
}

/// The universal prompt's front end.
#[component]
pub fn Paste(set_screen: WriteSignal<Screen>, settings: ReadSignal<Settings>) -> impl IntoView {
    let (projects, set_projects) = signal(Vec::<Project>::new());
    let (selected, set_selected) = signal(String::new());
    let (text, set_text) = signal(String::new());
    let (job, set_job) = signal(Option::<Job>::None);
    // The project's recent loads: a finished paste lives here, not in the
    // active slot, so returning to the screen starts clean.
    let (history, set_history) = signal(Vec::<Job>::new());
    let (error, set_error) = signal(String::new());
    // Seconds on the wait, and the verb it is saying.
    let (elapsed, set_elapsed) = signal(0u64);
    let (verb, set_verb) = signal(VERBS[0]);
    // One poll loop per job; a newer job retires the older loop.
    let (run, set_run) = signal(0u64);

    let running = move || {
        job.get()
            .is_some_and(|job| matches!(job.status.as_str(), "queued" | "running"))
    };
    let done = move || job.get().is_some_and(|job| job.status == "done");

    // A component body runs once; a plain spawn is all "fetch on mount" is.
    leptos::task::spawn_local(async move {
        match api::get::<Vec<Project>>("/api/projects").await {
            Ok(list) => {
                // The project last chosen here, then the settings default,
                // then the most recently fed one.
                let remembered = remembered_project();
                let default_id = settings.get_untracked().default_project_id;
                let pick = remembered
                    .as_ref()
                    .and_then(|id| list.iter().find(|project| &project.id == id))
                    .or_else(|| {
                        default_id
                            .as_ref()
                            .and_then(|id| list.iter().find(|project| &project.id == id))
                    })
                    .or_else(|| list.first());
                if let Some(first) = pick {
                    set_selected.set(first.id.clone());
                    remember_project(&first.id);
                }
                set_projects.set(list);
            }
            Err(err) => set_error.set(err),
        }
    });

    // The history follows the chosen project.
    Effect::new(move |_| {
        let project = selected.get();
        if project.is_empty() {
            return;
        }
        leptos::task::spawn_local(async move {
            match api::get::<Vec<Job>>(&format!("/api/projects/{project}/jobs")).await {
                Ok(list) => set_history.set(list),
                Err(err) => set_error.set(err),
            }
        });
    });

    // Follow a job by id: poll its row, tick the timer, rotate the verbs.
    let follow = move |id: String| {
        set_run.update(|value| *value += 1);
        let this_run = run.get_untracked();
        set_elapsed.set(0);
        let verbs = shuffled_verbs();
        set_verb.set(verbs[0]);
        leptos::task::spawn_local(async move {
            let mut seconds = 0u64;
            loop {
                if run.get_untracked() != this_run {
                    break;
                }
                match api::get::<Job>(&format!("/api/jobs/{id}")).await {
                    Ok(current) => {
                        let terminal =
                            matches!(current.status.as_str(), "done" | "failed" | "cancelled");
                        let project = current.project_id.clone();
                        set_job.set(Some(current));
                        if terminal {
                            // The finished load moves to the history list.
                            if let Ok(list) =
                                api::get::<Vec<Job>>(&format!("/api/projects/{project}/jobs")).await
                            {
                                set_history.set(list);
                            }
                            break;
                        }
                    }
                    Err(err) => {
                        set_error.set(err);
                        break;
                    }
                }
                sleep_ms(1_000).await;
                seconds += 1;
                if run.get_untracked() != this_run {
                    break;
                }
                set_elapsed.set(seconds);
                if seconds.is_multiple_of(4) {
                    set_verb.set(verbs[(seconds / 4) as usize % verbs.len()]);
                }
            }
        });
    };

    // Rejoin only work that is still in flight; a finished load belongs to
    // the history, and returning to the screen starts clean.
    leptos::task::spawn_local(async move {
        if let Some(id) = remembered() {
            match api::get::<Job>(&format!("/api/jobs/{id}")).await {
                Ok(current) if matches!(current.status.as_str(), "queued" | "running") => {
                    set_job.set(Some(current));
                    follow(id);
                }
                _ => forget(),
            }
        }
    });

    let paste_from_clipboard = move |_| {
        let set_text = set_text;
        let set_error = set_error;
        leptos::task::spawn_local(async move {
            match api::read_clipboard().await {
                Ok(clip) => {
                    set_text.set(clip);
                    set_error.set(String::new());
                }
                Err(err) => set_error.set(err),
            }
        });
    };

    let feed = move |_| {
        if running() {
            return;
        }
        let selected = selected.get_untracked();
        let pasted = text.get_untracked();
        if selected.is_empty() || pasted.trim().is_empty() {
            set_error.set("pick a project and paste something first".to_owned());
            return;
        }
        set_error.set(String::new());
        set_text.set(String::new());
        let body = serde_json::json!({ "text": pasted }).to_string();
        leptos::task::spawn_local(async move {
            match api::post::<Job>(&format!("/api/projects/{selected}/ingest"), &body).await {
                Ok(job) => {
                    remember(&job.id);
                    follow(job.id);
                }
                Err(err) => set_error.set(err),
            }
        });
    };

    let cancel = move |_| {
        let Some(current) = job.get_untracked() else {
            return;
        };
        let id = current.id;
        leptos::task::spawn_local(async move {
            if let Err(err) = api::post_empty(&format!("/api/jobs/{id}/cancel")).await {
                set_error.set(err);
            }
        });
    };

    let paste_more = move |_| {
        set_job.set(None);
        set_error.set(String::new());
        forget();
    };

    // The words just added are the ones to train: the done screen goes to the
    // project the job was for, not back to a picker.
    let train_project = move |_| {
        let project = job.get_untracked().and_then(|job| {
            projects
                .get_untracked()
                .into_iter()
                .find(|project| project.id == job.project_id)
        });
        match project {
            Some(project) => set_screen.set(Screen::Training(project)),
            None => set_screen.set(Screen::Projects),
        }
    };

    let list = move || projects.get();
    let lines = move || job_lines(job.get());

    view! {
        <div class="screen">
            <Header title="Paste" set_screen />
            <div class="paste">
                <select on:change=move |event| {
                    let project = event_target_value(&event);
                    remember_project(&project);
                    set_selected.set(project);
                }>
                    // A closure, not a call: the projects arrive after the
                    // first render, and a static child would keep the empty
                    // list it was built with.
                    {move || {
                        list()
                            .into_iter()
                            .map(|project| {
                                let id = project.id.clone();
                                let name = project.name.clone();
                                view! {
                                    <option value=id.clone() selected=move || selected.get() == id>
                                        {name}
                                    </option>
                                }
                            })
                            .collect::<Vec<_>>()
                    }}
                </select>

                <textarea
                    placeholder="Paste anything: a sentence, a chapter, a film's subtitles…"
                    rows="8"
                    prop:value=move || text.get()
                    on:input=move |event| {
                        set_text.set(event_target_value(&event));
                    }
                />

                <div class="row">
                    <button on:click=paste_from_clipboard disabled=running>
                        "Paste from clipboard"
                    </button>
                    <button
                        class="primary"
                        on:click=feed
                        disabled=move || running() || done()
                    >
                        {move || {
                            if done() {
                                "Done"
                            } else if running() {
                                "Working…"
                            } else {
                                "Feed it"
                            }
                        }}
                    </button>
                    {move || {
                        running().then(|| {
                            view! { <button on:click=cancel>"Cancel"</button> }
                        })
                    }}
                </div>

                // The wait is minutes long on a big paste, and the pipeline is
                // quiet for most of it; a spinner, a timer and a rotating verb
                // say it is working.
                {move || {
                    running().then(|| {
                        view! {
                            <div class="progress">
                                <span class="spinner"></span>
                                <span class="verb">{verb.get()}"…"</span>
                                <span class="elapsed">{format!("{}s", elapsed.get())}</span>
                            </div>
                        }
                    })
                }}

                {move || {
                    done().then(|| {
                        view! {
                            <div class="row">
                                <button class="primary" on:click=paste_more>"Paste more"</button>
                                <button on:click=train_project>"Flashcards"</button>
                            </div>
                        }
                    })
                }}

                {move || match job.get() {
                    Some(current) if current.status == "cancelled" => {
                        Some(view! { <p class="error">"Cancelled."</p> }.into_any())
                    }
                    Some(current) if current.status == "failed" => Some(
                        view! { <p class="error">{current.error.unwrap_or_default()}</p> }
                            .into_any(),
                    ),
                    _ => None,
                }}

                {move || {
                    let message = error.get();
                    (!message.is_empty()).then(|| view! { <p class="error">{message}</p> })
                }}

                <ol class="log">
                    {move || {
                        lines()
                            .into_iter()
                            .map(|line| match line {
                                LogLine::Phase(message) => view! {
                                    <li class="phase">{message}</li>
                                },
                                LogLine::Report(message) => view! {
                                    <li class="report">{message}</li>
                                },
                            })
                            .collect::<Vec<_>>()
                    }}
                </ol>

                // The project's recent loads: a finished paste lives here, so
                // returning to the screen starts clean but loses nothing.
                {move || {
                    let loads = history.get();
                    (!loads.is_empty()).then(|| {
                        view! {
                            <h2>"Recent loads"</h2>
                            <ul class="history">
                                {loads
                                    .into_iter()
                                    .map(|load| {
                                        let when = load
                                            .created_at
                                            .get(0..16)
                                            .unwrap_or(&load.created_at)
                                            .replace('T', " ");
                                        let what = match load.status.as_str() {
                                            "done" => load
                                                .note
                                                .clone()
                                                .unwrap_or_else(|| "done".to_owned()),
                                            "failed" => load
                                                .error
                                                .clone()
                                                .unwrap_or_else(|| "failed".to_owned()),
                                            "cancelled" => "cancelled".to_owned(),
                                            other => format!("{other}…"),
                                        };
                                        view! {
                                            <li>
                                                <span class="when">{when}</span>
                                                <span class="what">{what}</span>
                                            </li>
                                        }
                                    })
                                    .collect::<Vec<_>>()}
                            </ul>
                        }
                    })
                }}
            </div>
        </div>
    }
}

/// What the wait is doing, in the pipeline's own words. Every one is a verb
/// this paste actually performs; a new run shuffles the order so the screen
/// does not recite the same list every time.
const VERBS: &[&str] = &[
    "Slicing",
    "Sifting",
    "Counting",
    "Gleaning",
    "Looking up",
    "Cross-checking",
    "Cataloguing",
    "Filing",
    "Sorting",
    "Consulting the dictionary",
];

/// A fresh rotation for one run: the browser's randomness is enough to keep
/// a repeated paste from narrating itself identically.
fn shuffled_verbs() -> Vec<&'static str> {
    let mut verbs = VERBS.to_vec();
    for index in (1..verbs.len()).rev() {
        let swap = (js_sys::Math::random() * (index + 1) as f64) as usize;
        verbs.swap(index, swap);
    }
    verbs
}

/// The log, derived from the job row: the phases that happened, and the
/// report when the paste is done.
fn job_lines(job: Option<Job>) -> Vec<LogLine> {
    let Some(job) = job else {
        return Vec::new();
    };
    let mut lines = Vec::new();
    if job.phase != "queued" {
        lines.push(LogLine::Phase("Slicing…".to_owned()));
    }
    if let (Some(sentences), Some(words)) = (job.sentences, job.words) {
        lines.push(LogLine::Phase(format!(
            "Indexed {sentences} sentences, {words} words."
        )));
    }
    if job.status == "done" {
        lines.push(LogLine::Phase(format!(
            "Looked up {} dictionary entries.",
            job.enriched
        )));
        if let Some(note) = &job.note {
            lines.push(LogLine::Report(note.clone()));
        }
    }
    lines
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn remembered() -> Option<String> {
    storage()?.get_item(JOB_KEY).ok().flatten()
}

fn remember(id: &str) {
    if let Some(storage) = storage() {
        let _ = storage.set_item(JOB_KEY, id);
    }
}

fn forget() {
    if let Some(storage) = storage() {
        let _ = storage.remove_item(JOB_KEY);
    }
}

fn remembered_project() -> Option<String> {
    storage()?.get_item(PROJECT_KEY).ok().flatten()
}

fn remember_project(id: &str) {
    if let Some(storage) = storage() {
        let _ = storage.set_item(PROJECT_KEY, id);
    }
}
