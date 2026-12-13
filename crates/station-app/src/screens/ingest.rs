//! The paste screen: a project, a box that grows, a browser-native paste
//! button, and the queued job's progress — which the server keeps, so this
//! screen can leave and come back to the same paste.
//!
//! The project is an explicit choice: nothing is preselected, the feed button
//! stays disabled until one is, and the picker shows each project's name and
//! word count. A paste that landed in the wrong project was the incident this
//! screen is shaped to prevent.

use leptos::prelude::*;

use crate::api::{self, Job, JobEntry, Project};
use crate::app::Screen;
use crate::screens::Header;
use crate::settings::Settings;
use crate::timer::sleep_ms;

/// The key a running job's id is remembered under, so a reload or a return to
/// this screen rejoins the paste instead of losing it.
const JOB_KEY: &str = "flashcard-station:job";

/// The universal prompt's front end.
#[component]
pub fn Paste(set_screen: WriteSignal<Screen>, settings: ReadSignal<Settings>) -> impl IntoView {
    let (projects, set_projects) = signal(Vec::<Project>::new());
    let (selected, set_selected) = signal(String::new());
    // Whether the project list has arrived. The empty state belongs to a
    // person with no projects, not to the moment before the fetch answers.
    let (listed, set_listed) = signal(false);
    let (text, set_text) = signal(String::new());
    // The opt-in dialogue flag: only a conversation the learner took part in
    // is analysed for difficulty signals. Reset after each paste, so the
    // next one is opt-in again.
    let (dialogue, set_dialogue) = signal(false);
    let (job, set_job) = signal(Option::<Job>::None);
    // The newest loads across every project: a finished paste lives here,
    // not in the active slot, so returning to the screen starts clean.
    let (loads, set_loads) = signal(Vec::<JobEntry>::new());
    let (error, set_error) = signal(String::new());
    // A clock for the running step's timer; the finished steps read their
    // wall times off the job row instead.
    let (now_ms, set_now) = signal(js_sys::Date::now());
    let (verb, set_verb) = signal(VERBS[0]);
    // One poll loop per job; a newer job retires the older loop.
    let (run, set_run) = signal(0u64);

    let running = move || {
        job.get()
            .is_some_and(|job| matches!(job.status.as_str(), "queued" | "running"))
    };
    let done = move || job.get().is_some_and(|job| job.status == "done");

    // A component body runs once; a plain spawn is all "fetch on mount" is.
    // Nothing is selected here: the feed button waits for the person to pick.
    leptos::task::spawn_local(async move {
        match api::get::<Vec<Project>>("/api/projects").await {
            Ok(list) => set_projects.set(list),
            Err(err) => set_error.set(err),
        }
        set_listed.set(true);
    });

    // The widget lists the newest loads across every project, whatever the
    // dropdown says.
    leptos::task::spawn_local(async move {
        if let Ok(list) = api::get::<Vec<JobEntry>>("/api/jobs").await {
            set_loads.set(list.into_iter().take(8).collect());
        }
    });

    // Follow a job by id: poll its row, tick the running step's timer, rotate
    // the verbs.
    let follow = move |id: String| {
        set_run.update(|value| *value += 1);
        let this_run = run.get_untracked();
        set_now.set(js_sys::Date::now());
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
                        set_job.set(Some(current));
                        if terminal {
                            // The finished load moves to the widget, and the
                            // picker's counts move with the words it added.
                            if let Ok(list) = api::get::<Vec<JobEntry>>("/api/jobs").await {
                                set_loads.set(list.into_iter().take(8).collect());
                            }
                            if let Ok(list) = api::get::<Vec<Project>>("/api/projects").await {
                                set_projects.set(list);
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
                set_now.set(js_sys::Date::now());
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
        let conversation = dialogue.get_untracked();
        let conversion = settings.get_untracked().conversion;
        if selected.is_empty() || pasted.trim().is_empty() {
            set_error.set("pick a project and paste something first".to_owned());
            return;
        }
        set_error.set(String::new());
        set_text.set(String::new());
        set_dialogue.set(false);
        let body = serde_json::json!({
            "text": pasted,
            "dialogue": conversation,
            "conversion": conversion,
        })
        .to_string();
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

    let toggle_dialogue = move |_| {
        set_dialogue.update(|value| *value = !*value);
    };

    view! {
        <div class="screen">
            <Header title="Paste" set_screen />
            <div class="paste">
                // The project picker: one card per project, its name and its
                // active word count, the chosen one visibly pressed. A
                // closure, not a call: the projects arrive after the first
                // render.
                {move || {
                    let list = projects.get();
                    if list.is_empty() {
                        return listed
                            .get()
                            .then(|| {
                                view! {
                                    <p class="hint">"No projects yet."</p>
                                    <button
                                        class="primary"
                                        on:click=move |_| set_screen.set(Screen::Settings)
                                    >
                                        "Create a project"
                                    </button>
                                }
                            })
                            .into_any();
                    }
                    view! {
                        <div class="project-picker" role="group" aria-label="Project">
                            {list
                                .into_iter()
                                .map(|project| {
                                    let chosen = project.id.clone();
                                    let pick = project.id.clone();
                                    view! {
                                        <button
                                            class="project-choice"
                                            id=format!("project-{}", project.id)
                                            aria-pressed=move || {
                                                (selected.get() == chosen).to_string()
                                            }
                                            disabled=running
                                            on:click=move |_| set_selected.set(pick.clone())
                                        >
                                            <span class="project-name">{project.name}</span>
                                            <span class="project-count">
                                                {format!("{} words", project.words)}
                                            </span>
                                        </button>
                                    }
                                })
                                .collect::<Vec<_>>()}
                        </div>
                    }
                        .into_any()
                }}

                <textarea
                    placeholder="Paste anything: a sentence, a chapter, a film's subtitles…"
                    rows="8"
                    prop:value=move || text.get()
                    on:input=move |event| {
                        set_text.set(event_target_value(&event));
                    }
                />

                // Opt-in per paste: a textbook dialogue looks exactly like a
                // conversation, so only the learner can say which one this is.
                <label class="dialogue">
                    <input
                        type="checkbox"
                        prop:checked=move || dialogue.get()
                        disabled=running
                        on:change=toggle_dialogue
                    />
                    " This is a conversation I took part in"
                </label>

                <div class="row">
                    <button on:click=paste_from_clipboard disabled=running>
                        "Paste from clipboard"
                    </button>
                    <button
                        class="primary"
                        on:click=feed
                        disabled=move || running() || done() || selected.get().is_empty()
                    >
                        {move || {
                            if done() {
                                "Done"
                            } else if running() {
                                "Working…"
                            } else if selected.get().is_empty() {
                                "Pick a project"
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

                // The paste as a timeline: each finished step keeps its wall
                // time in the margin, and the step still running is the last
                // item — spinner, rolling verb and a live timer, aligned with
                // the list it belongs to.
                {move || {
                    let current = job.get()?;
                    let (steps, total) = timeline(&current, now_ms.get(), verb.get());
                    if steps.is_empty() && total.is_none() {
                        return None;
                    }
                    Some(view! {
                        <ol class="log">
                            {steps
                                .into_iter()
                                .map(|step| {
                                    if step.active {
                                        view! {
                                            <li class="active">
                                                <span class="spinner"></span>
                                                {step.text}
                                                <span class="took">{step.took}</span>
                                            </li>
                                        }
                                            .into_any()
                                    } else {
                                        view! {
                                            <li class="phase">
                                                {step.text}
                                                <span class="took">{step.took}</span>
                                            </li>
                                        }
                                            .into_any()
                                    }
                                })
                                .collect::<Vec<_>>()}
                        </ol>
                        {total.map(|total| view! { <p class="report">{total}</p> })}
                    })
                }}

                // The newest loads across every project: a finished paste
                // lives here, so returning to the screen starts clean but
                // loses nothing. Each row names the project it went into and
                // opens the load's dictionary page.
                {move || {
                    let entries = loads.get();
                    (!entries.is_empty()).then(|| {
                        view! {
                            <h2>"Recent loads"</h2>
                            <ul class="loads">
                                {entries
                                    .into_iter()
                                    .map(|entry| {
                                        let when = entry
                                            .job
                                            .created_at
                                            .get(0..16)
                                            .unwrap_or(&entry.job.created_at)
                                            .replace('T', " ");
                                        let what = match entry.job.status.as_str() {
                                            "done" => {
                                                entry.job.note.clone().unwrap_or_else(|| "done".to_owned())
                                            }
                                            "failed" => entry
                                                .job
                                                .error
                                                .clone()
                                                .unwrap_or_else(|| "failed".to_owned()),
                                            "cancelled" => "cancelled".to_owned(),
                                            other => format!("{other}…"),
                                        };
                                        let project = entry.project_name.clone();
                                        let dump_id = entry.job.dump_id.clone();
                                        let open = dump_id.clone();
                                        view! {
                                            <li>
                                                <button
                                                    class="load-row"
                                                    disabled=dump_id.is_none()
                                                    on:click=move |_| {
                                                        if let Some(id) = open.clone() {
                                                            set_screen.set(Screen::Load(id));
                                                        }
                                                    }
                                                >
                                                    <span class="when">{when}</span>
                                                    <span class="project">{project}</span>
                                                    <span class="what">{what}</span>
                                                </button>
                                            </li>
                                        }
                                    })
                                    .collect::<Vec<_>>()}
                            </ul>
                            <div class="row">
                                <button on:click=move |_| set_screen.set(Screen::Loads(None))>
                                    "All loads"
                                </button>
                            </div>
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

/// One line of the paste timeline: the step, the wall time it took, and
/// whether it is the one running now.
struct Step {
    text: String,
    took: String,
    active: bool,
}

/// A timestamp from the job row as browser milliseconds; absent or invalid
/// stamps parse to nothing.
fn parse_ms(stamp: &Option<String>) -> Option<f64> {
    stamp
        .as_ref()
        .map(|text| js_sys::Date::parse(text))
        .filter(|ms| !ms.is_nan())
}

/// A duration the way a person reads it: sub-second tenths, whole seconds,
/// then minutes and hours.
fn fmt_ms(ms: f64) -> String {
    let seconds = (ms / 1000.0).max(0.0);
    if seconds < 1.0 {
        format!("{seconds:.1}s")
    } else if seconds < 60.0 {
        format!("{seconds:.0}s")
    } else if seconds < 3600.0 {
        let minutes = (seconds / 60.0).floor();
        format!("{minutes:.0}m {:.0}s", seconds - minutes * 60.0)
    } else {
        let hours = (seconds / 3600.0).floor();
        let minutes = ((seconds - hours * 3600.0) / 60.0).floor();
        format!("{hours:.0}h {minutes:.0}m")
    }
}

/// The paste as a timeline: finished steps with their times, then — while the
/// job runs — the current step as the rolling verb with a live timer, and
/// when it is done the total.
fn timeline(job: &Job, now_ms: f64, verb: &str) -> (Vec<Step>, Option<String>) {
    let start = parse_ms(&job.started_at);
    let mut steps = Vec::new();

    if let (Some(start), Some(sliced)) = (start, parse_ms(&job.sliced_at)) {
        steps.push(Step {
            text: "Separating words…".to_owned(),
            took: fmt_ms(sliced - start),
            active: false,
        });
    }
    if let (Some(sliced), Some(indexed), Some(sentences), Some(words)) = (
        parse_ms(&job.sliced_at),
        parse_ms(&job.indexed_at),
        job.sentences,
        job.words,
    ) {
        steps.push(Step {
            text: format!("Indexing {sentences} sentences, {words} words…"),
            took: fmt_ms(indexed - sliced),
            active: false,
        });
    }
    if let (Some(indexed), Some(enriched)) = (parse_ms(&job.indexed_at), parse_ms(&job.enriched_at))
    {
        steps.push(Step {
            text: format!("Looking up {} dictionary entries…", job.enriched),
            took: fmt_ms(enriched - indexed),
            active: false,
        });
    }

    if matches!(job.status.as_str(), "queued" | "running") {
        let phase_start = parse_ms(&job.indexed_at)
            .or_else(|| parse_ms(&job.sliced_at))
            .or(start)
            .unwrap_or(now_ms);
        steps.push(Step {
            text: format!("{verb}…"),
            took: fmt_ms(now_ms - phase_start),
            active: true,
        });
    }

    let total = if job.status == "done" {
        match (start, parse_ms(&job.finished_at)) {
            (Some(start), Some(finished)) => {
                Some(format!("Finished in {}", fmt_ms(finished - start)))
            }
            _ => None,
        }
    } else {
        None
    };
    (steps, total)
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
