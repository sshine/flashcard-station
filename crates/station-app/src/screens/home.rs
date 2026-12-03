//! The home screen: two buttons and a settings link, nothing else.

use leptos::prelude::*;

use crate::app::Screen;

/// The start screen.
#[component]
pub fn Home(set_screen: WriteSignal<Screen>) -> impl IntoView {
    view! {
        <div class="home">
            <h1>"flashcard-station"</h1>
            <nav>
                <button class="primary" on:click=move |_| set_screen.set(Screen::Paste)>
                    <span class="glyph">"贴"</span>
                    <span>"Paste text"</span>
                </button>
                <button class="primary" on:click=move |_| set_screen.set(Screen::Projects)>
                    <span class="glyph">"卡"</span>
                    <span>"Flashcards"</span>
                </button>
                <button on:click=move |_| set_screen.set(Screen::Settings)>
                    <span class="glyph">"设"</span>
                    <span>"Settings"</span>
                </button>
                <button on:click=move |_| set_screen.set(Screen::Stats)>
                    <span class="glyph">"统"</span>
                    <span>"Statistics"</span>
                </button>
            </nav>
        </div>
    }
}
