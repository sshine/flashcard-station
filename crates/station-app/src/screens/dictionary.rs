//! A project's dictionary: every word its pastes brought in.

use leptos::prelude::*;

use crate::api::{self, DictionaryView, Project};
use crate::app::Screen;
use crate::screens::{Header, WordTable};

#[component]
pub fn Dictionary(project: Project, set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (dictionary, set_dictionary) = signal(Option::<DictionaryView>::None);
    let (error, set_error) = signal(String::new());

    let project_id = project.id.clone();
    leptos::task::spawn_local(async move {
        match api::get::<DictionaryView>(&format!("/api/projects/{project_id}/dictionary")).await {
            Ok(view) => set_dictionary.set(Some(view)),
            Err(err) => set_error.set(err),
        }
    });

    let for_loads = project.clone();
    let for_training = project.clone();
    let for_words = project.id.clone();

    view! {
        <div class="screen">
            <Header title="Dictionary" set_screen />
            <h2>{project.name.clone()}</h2>
            {move || {
                match dictionary.get() {
                    None => {
                        let message = error.get();
                        (!message.is_empty())
                            .then(|| view! { <p class="error">{message}</p> })
                            .into_any()
                    }
                    Some(view) => {
                        let count = view.words.len();
                        // Per-call clones: the closure is rendered again
                        // whenever the data moves, and must stay callable.
                        let for_loads = for_loads.clone();
                        let for_training = for_training.clone();
                        let for_words = for_words.clone();
                        view! {
                            <p class="hint">{format!("{count} words")}</p>
                            <WordTable words=view.words project_id=for_words />
                            <div class="row">
                                <button on:click=move |_| {
                                    set_screen.set(Screen::Loads(Some(for_loads.clone())))
                                }>"All loads"</button>
                                <button on:click=move |_| {
                                    set_screen.set(Screen::Training(for_training.clone()))
                                }>"Train"</button>
                            </div>
                        }
                            .into_any()
                    }
                }
            }}
        </div>
    }
}
