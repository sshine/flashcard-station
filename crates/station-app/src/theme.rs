//! Light/dark appearance: stored in localStorage, applied to the root element
//! as `data-theme`. The stylesheet falls back to the system preference when no
//! explicit choice is stored.

use leptos::prelude::*;

/// The key the chosen appearance is remembered under. The app shell reads the
/// same key before wasm boots, so a stored dark theme paints without a flash.
const KEY: &str = "flashcard-station:theme";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Theme {
    Light,
    Dark,
}

impl Theme {
    fn as_str(self) -> &'static str {
        match self {
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }

    fn from_str(raw: &str) -> Option<Self> {
        match raw {
            "light" => Some(Theme::Light),
            "dark" => Some(Theme::Dark),
            _ => None,
        }
    }

    fn other(self) -> Self {
        match self {
            Theme::Light => Theme::Dark,
            Theme::Dark => Theme::Light,
        }
    }

    fn label(self) -> &'static str {
        match self {
            Theme::Light => "Light",
            Theme::Dark => "Dark",
        }
    }

    fn lower(self) -> &'static str {
        match self {
            Theme::Light => "light",
            Theme::Dark => "dark",
        }
    }
}

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn stored() -> Option<Theme> {
    let raw = storage()?.get_item(KEY).ok().flatten()?;
    Theme::from_str(&raw)
}

fn root() -> Option<web_sys::Element> {
    web_sys::window()?.document()?.document_element()
}

fn system() -> Theme {
    let dark = web_sys::window()
        .and_then(|window| {
            window
                .match_media("(prefers-color-scheme: dark)")
                .ok()
                .flatten()
        })
        .is_some_and(|query| query.matches());
    if dark { Theme::Dark } else { Theme::Light }
}

fn current() -> Theme {
    root()
        .and_then(|root| root.get_attribute("data-theme"))
        .as_deref()
        .and_then(Theme::from_str)
        .unwrap_or_else(system)
}

fn apply(theme: Theme) {
    if let Some(root) = root() {
        let _ = root.set_attribute("data-theme", theme.as_str());
    }
}

fn remember(theme: Theme) {
    if let Some(storage) = storage() {
        let _ = storage.set_item(KEY, theme.as_str());
    }
}

/// Applies a remembered explicit choice before the first component mounts.
pub fn init() {
    if let Some(theme) = stored() {
        apply(theme);
    }
}

/// The compact light/dark switch pinned to the upper right corner.
#[component]
pub fn ThemeToggle() -> impl IntoView {
    let (theme, set_theme) = signal(current());
    let toggle = move |_| {
        let next = theme.get_untracked().other();
        apply(next);
        remember(next);
        set_theme.set(next);
    };

    view! {
        <button
            type="button"
            class="theme-toggle"
            aria-label=move || format!("Switch to {} mode", theme.get().other().lower())
            title=move || format!("Switch to {} mode", theme.get().other().lower())
            on:click=toggle
        >
            {move || match theme.get() {
                Theme::Light => view! {
                    <svg
                        class="theme-icon"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        aria-hidden="true"
                    >
                        <path d="M21 12.8A9 9 0 1 1 11.2 3 7 7 0 0 0 21 12.8Z" />
                    </svg>
                    <span>{Theme::Dark.label()}</span>
                }
                .into_any(),
                Theme::Dark => view! {
                    <svg
                        class="theme-icon"
                        viewBox="0 0 24 24"
                        fill="none"
                        stroke="currentColor"
                        stroke-width="2"
                        stroke-linecap="round"
                        stroke-linejoin="round"
                        aria-hidden="true"
                    >
                        <circle cx="12" cy="12" r="4" />
                        <path d="M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M4.93 19.07l1.41-1.41M17.66 6.34l1.41-1.41" />
                    </svg>
                    <span>{Theme::Light.label()}</span>
                }
                .into_any(),
            }}
        </button>
    }
}
