//! The app root: the screen switch, and the settings that survive a reload.

use leptos::prelude::*;

use crate::api;
use crate::screens;
use crate::settings::Settings;

/// Where the user is. One signal, no router: every screen is one gesture from
/// the home screen, and nothing here is worth a bookmark yet.
#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Home,
    Paste,
    Projects,
    Training(api::Project),
    Settings,
}

/// The whole client-side application.
#[component]
pub fn App() -> impl IntoView {
    let (screen, set_screen) = signal(Screen::Home);
    // A write signal for every screen to save with; reading is a prop so a
    // settings change repaints the training screen too.
    let (settings, set_settings) = signal(Settings::load());

    move || {
        let screen_value = screen.get();
        // into_any: each arm renders a different component, and every
        // component's `impl IntoView` is its own opaque type.
        match screen_value {
            Screen::Home => view! {
                <screens::home::Home set_screen />
            }
            .into_any(),
            Screen::Paste => view! {
                <screens::ingest::Paste set_screen settings />
            }
            .into_any(),
            Screen::Projects => view! {
                <screens::projects::Projects set_screen />
            }
            .into_any(),
            Screen::Training(project) => view! {
                <screens::training::Training project set_screen settings set_settings />
            }
            .into_any(),
            Screen::Settings => view! {
                <screens::settings_screen::SettingsScreen set_screen settings set_settings />
            }
            .into_any(),
        }
    }
}
