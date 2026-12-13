//! The flashcard picker: one button per project, filling the screen, most
//! recently fed first — the same order the agent page lists them in. It is
//! the app's entry screen: entering the app should encourage training.

use leptos::prelude::*;

use crate::api::{self, Project};
use crate::app::Screen;
use crate::screens::Header;

/// The picker.
#[component]
pub fn Projects(set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (projects, set_projects) = signal(Vec::<Project>::new());
    let (error, set_error) = signal(String::new());

    // A component body runs once; a plain spawn is all "fetch on mount" is.
    leptos::task::spawn_local(async move {
        match api::get::<Vec<Project>>("/api/projects").await {
            Ok(list) => set_projects.set(list),
            Err(err) => set_error.set(err),
        }
    });

    move || {
        let list = projects.get();
        if !error.get().is_empty() {
            return view! {
                <div class="screen">
                    <Header title="Flashcards" set_screen />
                    <p class="error">{move || error.get()}</p>
                </div>
            }
            .into_any();
        }
        // The entry screen with no project to open: say so, and point at the
        // screen that creates one rather than an empty list.
        if list.is_empty() {
            return view! {
                <div class="screen">
                    <Header title="Flashcards" set_screen />
                    <p class="hint">
                        "No projects yet. Create one in the settings."
                    </p>
                    <div class="row">
                        <button
                            class="primary"
                            on:click=move |_| set_screen.set(Screen::Settings)
                        >
                            "Create a project"
                        </button>
                    </div>
                </div>
            }
            .into_any();
        }
        view! {
            <div class="screen">
                <Header title="Flashcards" set_screen />
                <div class="picker">
                    {list
                        .into_iter()
                        .map(|project| {
                            view! {
                                <button class="project"
                                    on:click=move |_| set_screen.set(Screen::Training(project.clone()))>
                                    {project.name.clone()}
                                </button>
                            }
                        })
                        .collect::<Vec<_>>()}
                </div>
            </div>
        }
        .into_any()
    }
}
