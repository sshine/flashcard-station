//! The screens: one file each, and the bar they share.

pub mod dictionary;
pub mod ingest;
pub mod load;
pub mod loads;
pub mod projects;
pub mod settings_screen;
pub mod stats;
pub mod training;

use leptos::prelude::*;

use crate::app::Screen;

/// The bar every screen wears: the screen's name and the app's own
/// navigation. The landing page at `/` is the one entry; inside the app these
/// are the four screens a session moves between.
#[component]
pub fn Header(
    title: &'static str,
    set_screen: leptos::prelude::WriteSignal<Screen>,
) -> impl IntoView {
    let tabs = [
        ("Paste", Screen::Paste),
        ("Projects", Screen::Projects),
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
        </header>
    }
}

/// The word table a dictionary page shows: the entry, and how often the text
/// uses it.
#[component]
pub fn WordTable(words: Vec<crate::api::DictionaryWord>) -> impl IntoView {
    view! {
        <table class="words">
            <thead>
                <tr>
                    <th>"汉字"</th>
                    <th>"pinyin"</th>
                    <th>"gloss"</th>
                    <th>"class"</th>
                    <th>"HSK"</th>
                    <th>"×"</th>
                </tr>
            </thead>
            <tbody>
                {words
                    .into_iter()
                    .map(|word| {
                        view! {
                            <tr>
                                <td class="hanzi">{word.hanzi}</td>
                                <td>{word.pinyin.unwrap_or_default()}</td>
                                <td>{word.gloss.unwrap_or_default()}</td>
                                <td class="class">{word.char_class.unwrap_or_default()}</td>
                                <td>
                                    {word.hsk_level
                                        .map(|level| level.to_string())
                                        .unwrap_or_default()}
                                </td>
                                <td class="count">{word.occurrences.to_string()}</td>
                            </tr>
                        }
                    })
                    .collect::<Vec<_>>()}
            </tbody>
        </table>
    }
}
