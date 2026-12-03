//! The screens: one file each, and a back button they share.

pub mod dictionary;
pub mod home;
pub mod ingest;
pub mod load;
pub mod loads;
pub mod projects;
pub mod settings_screen;
pub mod stats;
pub mod training;

use leptos::prelude::*;

use crate::app::Screen;

/// The bar every screen wears: a back arrow to the home screen, and the
/// screen's name.
#[component]
pub fn Header(
    title: &'static str,
    set_screen: leptos::prelude::WriteSignal<Screen>,
) -> impl IntoView {
    view! {
        <header>
            <button class="back" on:click=move |_| set_screen.set(Screen::Home)>
                <img src="/icons/back.svg" alt="back" class="icon"/>
            </button>
            <h1>{title}</h1>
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
