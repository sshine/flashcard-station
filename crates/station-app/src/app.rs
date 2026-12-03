//! The app root: the screen switch, and the settings that survive a reload.

use leptos::prelude::*;

use crate::api;
use crate::screens;
use crate::settings::Settings;

/// Where the user is. The URL names it: every screen has a fragment, a cold
/// link opens the screen it names, and the back button walks the same route
/// the clicks did.
#[derive(Clone, Debug, PartialEq)]
pub enum Screen {
    Home,
    Paste,
    Projects,
    Training(api::Project),
    Settings,
}

impl Screen {
    /// The fragment this screen lives at.
    fn fragment(&self) -> String {
        match self {
            Screen::Home => String::new(),
            Screen::Paste => "paste".to_owned(),
            Screen::Projects => "projects".to_owned(),
            Screen::Settings => "settings".to_owned(),
            Screen::Training(project) => format!("training/{}", project.id),
        }
    }
}

/// What a fragment names. Training carries only the project id: the name
/// comes from the API, so a cold link resolves it like any other fetch.
enum Route {
    Home,
    Paste,
    Projects,
    Settings,
    Training(String),
}

fn route_from_hash(hash: &str) -> Route {
    let fragment = hash.strip_prefix('#').unwrap_or(hash);
    match fragment {
        "" => Route::Home,
        "paste" => Route::Paste,
        "projects" => Route::Projects,
        "settings" => Route::Settings,
        other => match other.strip_prefix("training/") {
            Some(id) if !id.is_empty() => Route::Training(id.to_owned()),
            _ => Route::Home,
        },
    }
}

/// The current fragment, without the `#`, or empty where there is no window
/// (which is only ever a test).
fn current_fragment() -> String {
    web_sys::window()
        .and_then(|window| window.location().hash().ok())
        .map(|hash| hash.strip_prefix('#').unwrap_or(&hash).to_owned())
        .unwrap_or_default()
}

/// The whole client-side application.
#[component]
pub fn App() -> impl IntoView {
    let (screen, set_screen) = signal(Screen::Home);
    // A write signal for every screen to save with; reading is a prop so a
    // settings change repaints the training screen too.
    let (settings, set_settings) = signal(Settings::load());

    // Entering a route is setting the screen; the effect below puts it into
    // the URL, and the listener follows the URL back.
    let show = move |route: Route| match route {
        Route::Home => set_screen.set(Screen::Home),
        Route::Paste => set_screen.set(Screen::Paste),
        Route::Projects => set_screen.set(Screen::Projects),
        Route::Settings => set_screen.set(Screen::Settings),
        Route::Training(id) => {
            if let Screen::Training(current) = screen.get_untracked()
                && current.id == id
            {
                return;
            }
            leptos::task::spawn_local(async move {
                match api::get::<Vec<api::Project>>("/api/projects").await {
                    Ok(list) => match list.into_iter().find(|project| project.id == id) {
                        Some(project) => set_screen.set(Screen::Training(project)),
                        None => set_screen.set(Screen::Projects),
                    },
                    Err(_) => set_screen.set(Screen::Projects),
                }
            });
        }
    };

    // A cold link opens what it names; every later fragment change follows.
    show(route_from_hash(&current_fragment()));
    window_event_listener(leptos::ev::hashchange, move |_| {
        show(route_from_hash(&current_fragment()));
    });

    // And the other direction: a navigation writes its fragment, so a reload
    // and a copied address land on the same screen.
    Effect::new(move |_| {
        let wanted = screen.get().fragment();
        if current_fragment() != wanted
            && let Some(window) = web_sys::window()
        {
            let _ = window.location().set_hash(&wanted);
        }
    });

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
