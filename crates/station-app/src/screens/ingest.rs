//! The paste screen: a project, a box that grows, a browser-native paste
//! button, and the pipeline's phases arriving as they happen.

use leptos::prelude::*;

use crate::api::{self, IngestCounts, Project, Stats, StreamItem};
use crate::app::Screen;
use crate::screens::Header;
use crate::settings::Settings;
use crate::timer::sleep_ms;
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
    let (log, set_log) = signal(Vec::<LogLine>::new());
    let (running, set_running) = signal(false);
    let (error, set_error) = signal(String::new());
    // A run's identity: the ticker below stops when the next feed starts.
    let (run, set_run) = signal(0u64);
    // Seconds since the feed started, and the verb the wait is saying.
    let (elapsed, set_elapsed) = signal(0u64);
    let (verb, set_verb) = signal(VERBS[0]);
    // The pipeline said done, as opposed to merely not being busy.
    let (done, set_done) = signal(false);

    // A component body runs once; a plain spawn is all "fetch on mount" is.
    leptos::task::spawn_local(async move {
        match api::get::<Vec<Project>>("/api/projects").await {
            Ok(list) => {
                // The default the settings screen named, and failing that
                // the most recently fed project, which is what a fresh
                // paste almost always belongs to.
                let default_id = settings.get_untracked().default_project_id;
                let pick = list
                    .iter()
                    .find(|project| Some(&project.id) == default_id.as_ref())
                    .or_else(|| list.first());
                if let Some(first) = pick {
                    set_selected.set(first.id.clone());
                }
                set_projects.set(list);
            }
            Err(err) => set_error.set(err),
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
        let selected = selected.get_untracked();
        let pasted = text.get_untracked();
        if selected.is_empty() || pasted.trim().is_empty() {
            set_error.set("pick a project and paste something first".to_owned());
            return;
        }
        set_error.set(String::new());
        set_running.set(true);
        set_done.set(false);
        // No local "Slicing…" placeholder: the server's first phase says it,
        // and pre-seeding here printed it twice.
        set_log.set(Vec::new());
        set_elapsed.set(0);
        set_run.update(|value| *value += 1);
        let this_run = run.get_untracked();
        // Each run shuffles its own rotation of verbs; the wait is minutes
        // on a large paste, and a still screen reads as a hang.
        let verbs = shuffled_verbs();
        set_verb.set(verbs[0]);
        leptos::task::spawn_local(async move {
            let mut seconds = 0u64;
            loop {
                if run.get_untracked() != this_run {
                    break;
                }
                sleep_ms(1_000).await;
                seconds += 1;
                set_elapsed.set(seconds);
                if seconds.is_multiple_of(4) {
                    set_verb.set(verbs[(seconds / 4) as usize % verbs.len()]);
                }
            }
        });

        let set_log = set_log;
        let set_running = set_running;
        let set_error = set_error;
        let path = format!("/api/projects/{selected}/ingest");
        let body = serde_json::json!({ "text": pasted }).to_string();
        leptos::task::spawn_local(async move {
            let result = api::post_streaming(&path, &body, |item| match item {
                StreamItem::Phase(phase) => match phase {
                    api::PhaseEvent::Slicing => {
                        set_log.update(|log| log.push(LogLine::Phase("Slicing…".to_owned())));
                    }
                    api::PhaseEvent::Indexed { counts } => {
                        set_log.update(|log| {
                            log.push(LogLine::Phase(format!(
                                "Indexed {} sentences, {} words.",
                                counts.sentences, counts.distinct_words
                            )))
                        });
                    }
                    api::PhaseEvent::Enriched { looked_up } => {
                        set_log.update(|log| {
                            log.push(LogLine::Phase(format!(
                                "Looked up {looked_up} dictionary entries."
                            )))
                        });
                    }
                    api::PhaseEvent::Done { report } => {
                        set_log.update(|log| {
                            log.push(LogLine::Report(render(&report.counts, &report.stats)))
                        });
                        // The paste is archived and indexed; the wait is over,
                        // and the screen says so instead of leaving a button
                        // that looks like it might still be working.
                        set_done.set(true);
                    }
                },
                StreamItem::Failed { message } => {
                    set_log.update(|log| log.push(LogLine::Phase(message.clone())));
                    set_error.set(message);
                }
            })
            .await;
            match result {
                Ok(()) => set_running.set(false),
                Err(err) => {
                    set_error.set(err);
                    set_running.set(false);
                }
            }
        });
    };

    let list = move || projects.get();

    view! {
        <div class="screen">
            <Header title="Paste" set_screen />
            <div class="paste">
                <select on:change=move |event| {
                    set_selected.set(event_target_value(&event));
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
                    <button on:click=paste_from_clipboard disabled=move || running.get()>
                        "Paste from clipboard"
                    </button>
                    <button
                        class="primary"
                        on:click=feed
                        disabled=move || running.get() || done.get()
                    >
                        {move || {
                            if done.get() {
                                "Done"
                            } else if running.get() {
                                "Working…"
                            } else {
                                "Feed it"
                            }
                        }}
                    </button>
                </div>

                // The wait is minutes long on a big paste, and the pipeline is
                // quiet for most of it (the dictionary lookups take the time);
                // a spinner, a timer and a rotating verb say it is working.
                {move || {
                    (running.get() && !done.get()).then(|| {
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
                    done.get().then(|| {
                        view! {
                            <div class="row">
                                <button class="primary" on:click=move |_| {
                                    set_done.set(false);
                                    set_log.set(Vec::new());
                                    set_text.set(String::new());
                                }>"Paste more"</button>
                                <button on:click=move |_| set_screen.set(Screen::Projects)>
                                    "Flashcards"
                                </button>
                            </div>
                        }
                    })
                }}

                {move || {
                    let message = error.get();
                    (!message.is_empty()).then(|| view! { <p class="error">{message}</p> })
                }}

                <ol class="log">
                    {move || {
                        log.get()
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

/// The report's summary line: what the paste did, in one sentence.
fn render(counts: &IngestCounts, stats: &Stats) -> String {
    format!(
        "Added {} sentences and {} words ({} new). The project now holds {} \
         words; {} cards are due.",
        counts.sentences, counts.distinct_words, counts.new_words, stats.words, stats.due
    )
}
