//! The screens: one file each, and the bar they share.

pub mod dictionary;
pub mod exercises;
pub mod ingest;
pub mod load;
pub mod loads;
pub mod projects;
pub mod settings_screen;
pub mod stats;
pub mod training;

use leptos::prelude::*;

use crate::app::Screen;
use crate::theme::ThemeToggle;

/// The bar every screen wears: the screen's name and the app's own
/// navigation. The landing page at `/` is the one entry; inside the app these
/// are the four screens a session moves between.
#[component]
pub fn Header(
    title: &'static str,
    set_screen: leptos::prelude::WriteSignal<Screen>,
) -> impl IntoView {
    let tabs = [
        ("Flashcards", Screen::Projects),
        ("Exercises", Screen::Exercises(None)),
        ("Paste", Screen::Paste),
        ("Stats", Screen::Stats),
        ("Settings", Screen::Settings),
    ];
    view! {
        <header>
            <h1>{title}</h1>
            <nav class="tabs">
                {tabs
                    .into_iter()
                    .map(|(label, target)| {
                        view! {
                            <button on:click=move |_| set_screen.set(target.clone())>
                                {label}
                            </button>
                        }
                    })
                    .collect::<Vec<_>>()}
            </nav>
            <ThemeToggle />
        </header>
    }
}

/// The word table a dictionary page shows: the entry, and how often the text
/// uses it.
///
/// With a project, each word expands to its helper cards; the load page passes
/// no project and keeps the table static. Helpers are read-only footholds,
/// never cards, and the panel says so.
#[component]
pub fn WordTable(
    words: Vec<crate::api::DictionaryWord>,
    /// The project the words belong to, when the table may fetch helpers.
    #[prop(optional)]
    project_id: Option<String>,
) -> impl IntoView {
    view! {
        <div class="words-wrap">
            <table class="words">
                <thead>
                    <tr>
                        <th>"汉字"</th>
                        <th>"pinyin"</th>
                        <th>"gloss"</th>
                        <th class="class-col">"class"</th>
                        <th class="hsk-col">"HSK"</th>
                        <th>"×"</th>
                    </tr>
                </thead>
                <tbody>
                    {words
                        .into_iter()
                        .map(|word| {
                            view! { <WordRow word project_id=project_id.clone() /> }
                        })
                        .collect::<Vec<_>>()}
                </tbody>
            </table>
        </div>
    }
}

/// One dictionary row, and — when the table belongs to a project — the helper
/// panel it expands into. The word itself is the button, so the control is a
/// real `<button>` with `aria-expanded` and keyboard behaviour for free.
#[component]
fn WordRow(word: crate::api::DictionaryWord, project_id: Option<String>) -> impl IntoView {
    let (open, set_open) = signal(false);
    let (helpers, set_helpers) = signal(Option::<Result<crate::api::HelperSet, String>>::None);

    let hanzi = word.hanzi.clone();
    let pinyin = word.pinyin.clone().unwrap_or_default();
    let gloss = word.gloss.clone().unwrap_or_default();
    let char_class = word.char_class.clone().unwrap_or_default();
    let hsk_level = word
        .hsk_level
        .map(|level| level.to_string())
        .unwrap_or_default();
    let occurrences = word.occurrences.to_string();
    let panel_id = format!("helpers-{}", word.word_id);
    let interactive = project_id.is_some();

    let toggle = {
        let project_id = project_id.clone();
        let word_id = word.word_id.clone();
        move |_| {
            let opening = !open.get_untracked();
            set_open.set(opening);
            // Fetch once: reopening a fetched panel must not ask again.
            if opening
                && helpers.get_untracked().is_none()
                && let Some(project_id) = project_id.clone()
            {
                let word_id = word_id.clone();
                leptos::task::spawn_local(async move {
                    let path = format!("/api/projects/{project_id}/words/{word_id}/helpers");
                    let fetched = crate::api::get::<crate::api::HelperSet>(&path).await;
                    set_helpers.set(Some(fetched));
                });
            }
        }
    };

    let hanzi_cell = if interactive {
        view! {
            <button
                class="word-toggle"
                aria-expanded=move || open.get().to_string()
                aria-controls=panel_id.clone()
                aria-label=format!("Helpers for {hanzi}")
                on:click=toggle
            >
                {hanzi.clone()}
            </button>
        }
        .into_any()
    } else {
        view! { {hanzi.clone()} }.into_any()
    };

    view! {
        <tr>
            <td class="hanzi">{hanzi_cell}</td>
            <td>{pinyin}</td>
            <td>{gloss}</td>
            <td class="class-col">{char_class}</td>
            <td class="hsk-col">{hsk_level}</td>
            <td class="count">{occurrences}</td>
        </tr>
        {move || {
            (interactive && open.get())
                .then(|| {
                    view! {
                        <tr class="helper-row">
                            <td colspan="6">
                                <div class="helpers" id=panel_id.clone()>
                                    <p class="helper-note">"Helper, not a card"</p>
                                    <p class="helper-for">
                                        "A foothold for "
                                        <span class="nowrap">{hanzi.clone()}</span>
                                        "; it is not in the training queue."
                                    </p>
                                    {match helpers.get() {
                                        None => {
                                            view! { <p class="helper-empty">"Loading…"</p> }
                                                .into_any()
                                        }
                                        Some(Err(err)) => {
                                            view! { <p class="error">{err}</p> }.into_any()
                                        }
                                        Some(Ok(set)) if set.helpers.is_empty() => {
                                            view! {
                                                <p class="helper-empty">
                                                    "No helper for this word yet. It stands alone."
                                                </p>
                                            }
                                                .into_any()
                                        }
                                        Some(Ok(set)) => {
                                            view! {
                                                <ul class="helper-list">
                                                    {set
                                                        .helpers
                                                        .into_iter()
                                                        .map(|helper| {
                                                            view! {
                                                                <li class="helper">
                                                                    <span class="helper-hanzi">{helper.hanzi}</span>
                                                                    <span class="helper-pinyin">
                                                                        {helper.pinyin.unwrap_or_default()}
                                                                    </span>
                                                                    <span class="helper-gloss">
                                                                        {helper.gloss.unwrap_or_default()}
                                                                    </span>
                                                                    <span class="helper-kind">
                                                                        {helper_kind(&helper.kind)}
                                                                    </span>
                                                                    <span class="helper-reason">{helper.reason}</span>
                                                                </li>
                                                            }
                                                        })
                                                        .collect::<Vec<_>>()}
                                                </ul>
                                            }
                                                .into_any()
                                        }
                                    }}
                                </div>
                            </td>
                        </tr>
                    }
                })
        }}
    }
}

/// The human label for the API's stable `kind`.
fn helper_kind(kind: &str) -> &'static str {
    match kind {
        "shared-character" => "shared character",
        "component" => "component",
        _ => "related word",
    }
}
