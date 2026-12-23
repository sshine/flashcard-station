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
    Paste,
    Projects,
    Training(api::Project),
    Settings,
    /// Recent loads across every project, or one project's loads.
    Loads(Option<api::Project>),
    /// One load's dictionary page, by dump id.
    Load(String),
    /// A project's whole vocabulary.
    Dictionary(api::Project),
    /// The Exercises tab: the project picker, one project's sets, the
    /// generation picker and one generated set.
    Exercises(Option<api::Project>),
    ExerciseGenerate(api::Project),
    ExerciseSet(String),
    /// Totals, per-project progress and the last two weeks of activity.
    Stats,
}

impl Screen {
    /// The fragment this screen lives at.
    fn fragment(&self) -> String {
        match self {
            Screen::Paste => "paste".to_owned(),
            Screen::Projects => "projects".to_owned(),
            Screen::Settings => "settings".to_owned(),
            Screen::Training(project) => format!("training/{}", project.id),
            Screen::Loads(None) => "loads".to_owned(),
            Screen::Loads(Some(project)) => format!("loads/{}", project.id),
            Screen::Load(dump_id) => format!("load/{dump_id}"),
            Screen::Dictionary(project) => format!("dictionary/{}", project.id),
            Screen::Exercises(None) => "exercises".to_owned(),
            Screen::Exercises(Some(project)) => format!("exercises/{}", project.id),
            Screen::ExerciseGenerate(project) => format!("exercises/{}/generate", project.id),
            Screen::ExerciseSet(id) => format!("exercises/set/{id}"),
            Screen::Stats => "stats".to_owned(),
        }
    }
}

/// What a fragment names. Project-carrying routes carry only the id; the name
/// comes from the API, so a cold link resolves it like any other fetch.
enum Route {
    /// `/app` with no fragment: the app's entry, which the API decides —
    /// the paste screen, or the picker when the archive has no project yet.
    Root,
    Paste,
    Projects,
    Settings,
    Training(String),
    Loads(Option<String>),
    Load(String),
    Dictionary(String),
    Exercises(Option<String>),
    ExerciseGenerate(String),
    ExerciseSet(String),
    Stats,
}

fn route_from_hash(hash: &str) -> Route {
    let fragment = hash.strip_prefix('#').unwrap_or(hash);
    match fragment {
        "" => Route::Root,
        "paste" => Route::Paste,
        "projects" => Route::Projects,
        "settings" => Route::Settings,
        "loads" => Route::Loads(None),
        "stats" => Route::Stats,
        other => {
            if let Some(id) = other.strip_prefix("training/") {
                return Route::Training(id.to_owned());
            }
            if let Some(id) = other.strip_prefix("loads/") {
                return Route::Loads(Some(id.to_owned()));
            }
            if let Some(id) = other.strip_prefix("load/") {
                return Route::Load(id.to_owned());
            }
            if let Some(id) = other.strip_prefix("dictionary/") {
                return Route::Dictionary(id.to_owned());
            }
            if other == "exercises" {
                return Route::Exercises(None);
            }
            if let Some(id) = other.strip_prefix("exercises/set/") {
                return Route::ExerciseSet(id.to_owned());
            }
            if let Some(rest) = other.strip_prefix("exercises/") {
                if let Some(id) = rest.strip_suffix("/generate") {
                    return Route::ExerciseGenerate(id.to_owned());
                }
                if !rest.contains('/') {
                    return Route::Exercises(Some(rest.to_owned()));
                }
            }
            Route::Root
        }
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
    // The flashcards are the app's entry; a fragment names its own screen
    // and a bare `/app` opens the project picker.
    let (screen, set_screen) = signal(Screen::Projects);
    // Whether the entry screen is known. A fragment names it synchronously;
    // a bare `/app` has nothing to fetch before it can open the flashcards.
    let (started, set_started) = signal(false);
    // A write signal for every screen to save with; reading is a prop so a
    // settings change repaints the training screen too.
    let (settings, set_settings) = signal(Settings::load());

    // Entering a route is setting the screen; the effect below puts it into
    // the URL, and the listener follows the URL back.
    let show = move |route: Route| {
        if !matches!(route, Route::Root) && !started.get_untracked() {
            set_started.set(true);
        }
        match route {
            Route::Root => {
                // Flashcards first: entering the app should encourage
                // training, and a pasted text is the second-most common
                // activity. An empty picker says how to make a project.
                set_screen.set(Screen::Projects);
                set_started.set(true);
            }
            Route::Paste => set_screen.set(Screen::Paste),
            Route::Projects => set_screen.set(Screen::Projects),
            Route::Settings => set_screen.set(Screen::Settings),
            Route::Loads(None) => set_screen.set(Screen::Loads(None)),
            Route::Exercises(None) => set_screen.set(Screen::Exercises(None)),
            Route::ExerciseSet(id) => {
                if let Screen::ExerciseSet(current) = screen.get_untracked()
                    && current == id
                {
                    return;
                }
                set_screen.set(Screen::ExerciseSet(id));
            }
            Route::Stats => set_screen.set(Screen::Stats),
            Route::Load(dump_id) => set_screen.set(Screen::Load(dump_id)),
            Route::Exercises(Some(id)) => {
                if let Screen::Exercises(Some(current)) = screen.get_untracked()
                    && current.id == id
                {
                    return;
                }
                leptos::task::spawn_local(async move {
                    match api::get::<Vec<api::Project>>("/api/projects").await {
                        Ok(list) => match list.into_iter().find(|project| project.id == id) {
                            Some(project) => {
                                set_screen.set(Screen::Exercises(Some(project)));
                            }
                            None => set_screen.set(Screen::Exercises(None)),
                        },
                        Err(_) => set_screen.set(Screen::Exercises(None)),
                    }
                });
            }
            Route::ExerciseGenerate(id) => {
                if let Screen::ExerciseGenerate(current) = screen.get_untracked()
                    && current.id == id
                {
                    return;
                }
                leptos::task::spawn_local(async move {
                    match api::get::<Vec<api::Project>>("/api/projects").await {
                        Ok(list) => match list.into_iter().find(|project| project.id == id) {
                            Some(project) => {
                                set_screen.set(Screen::ExerciseGenerate(project));
                            }
                            None => set_screen.set(Screen::Exercises(None)),
                        },
                        Err(_) => set_screen.set(Screen::Exercises(None)),
                    }
                });
            }
            Route::Loads(Some(id)) => {
                if let Screen::Loads(Some(current)) = screen.get_untracked()
                    && current.id == id
                {
                    return;
                }
                leptos::task::spawn_local(async move {
                    match api::get::<Vec<api::Project>>("/api/projects").await {
                        Ok(list) => match list.into_iter().find(|project| project.id == id) {
                            Some(project) => set_screen.set(Screen::Loads(Some(project))),
                            None => set_screen.set(Screen::Loads(None)),
                        },
                        Err(_) => set_screen.set(Screen::Loads(None)),
                    }
                });
            }
            Route::Dictionary(id) => {
                if let Screen::Dictionary(current) = screen.get_untracked()
                    && current.id == id
                {
                    return;
                }
                leptos::task::spawn_local(async move {
                    match api::get::<Vec<api::Project>>("/api/projects").await {
                        Ok(list) => match list.into_iter().find(|project| project.id == id) {
                            Some(project) => set_screen.set(Screen::Dictionary(project)),
                            None => set_screen.set(Screen::Projects),
                        },
                        Err(_) => set_screen.set(Screen::Projects),
                    }
                });
            }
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
        if !started.get() {
            return;
        }
        let wanted = screen.get().fragment();
        if current_fragment() != wanted
            && let Some(window) = web_sys::window()
        {
            let _ = window.location().set_hash(&wanted);
        }
    });

    move || {
        if !started.get() {
            return view! {
                <div class="screen">
                    <p class="loading">"Loading…"</p>
                </div>
            }
            .into_any();
        }
        // into_any: each arm renders a different component, and every
        // component's `impl IntoView` is its own opaque type.
        match screen.get() {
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
            Screen::Loads(project) => view! {
                <screens::loads::Loads project set_screen />
            }
            .into_any(),
            Screen::Load(dump_id) => view! {
                <screens::load::LoadPage dump_id set_screen />
            }
            .into_any(),
            Screen::Dictionary(project) => view! {
                <screens::dictionary::Dictionary project set_screen />
            }
            .into_any(),
            Screen::Exercises(None) => view! {
                <screens::exercises::ExerciseProjects set_screen />
            }
            .into_any(),
            Screen::Exercises(Some(project)) => view! {
                <screens::exercises::ProjectExercises project set_screen />
            }
            .into_any(),
            Screen::ExerciseGenerate(project) => view! {
                <screens::exercises::GenerateExercises project set_screen />
            }
            .into_any(),
            Screen::ExerciseSet(set_id) => view! {
                <screens::exercises::ExerciseSetPage set_id set_screen settings set_settings />
            }
            .into_any(),
            Screen::Stats => view! {
                <screens::stats::Stats set_screen />
            }
            .into_any(),
        }
    }
}
