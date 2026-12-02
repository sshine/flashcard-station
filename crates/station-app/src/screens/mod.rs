//! The screens: one file each, and a back button they share.

pub mod home;
pub mod ingest;
pub mod projects;
pub mod settings_screen;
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
