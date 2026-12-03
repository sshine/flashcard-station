//! One load's dictionary page: the words this paste brought in, and the ways
//! out to its project.

use leptos::prelude::*;

use crate::api::{self, LoadView};
use crate::app::Screen;
use crate::screens::{Header, WordTable};

#[component]
pub fn LoadPage(dump_id: String, set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (load, set_load) = signal(Option::<LoadView>::None);
    let (error, set_error) = signal(String::new());

    leptos::task::spawn_local(async move {
        match api::get::<LoadView>(&format!("/api/loads/{dump_id}")).await {
            Ok(view) => set_load.set(Some(view)),
            Err(err) => set_error.set(err),
        }
    });

    view! {
        <div class="screen">
            <Header title="Load" set_screen />
            {move || {
                match load.get() {
                    None => {
                        let message = error.get();
                        (!message.is_empty())
                            .then(|| view! { <p class="error">{message}</p> })
                            .into_any()
                    }
                    Some(view) => {
                        let project = api::Project {
                            id: view.project_id.clone(),
                            name: view.project_name.clone(),
                        };
                        let for_loads = project.clone();
                        let for_dictionary = project.clone();
                        let when = view
                            .created_at
                            .get(0..16)
                            .unwrap_or(&view.created_at)
                            .replace('T', " ");
                        let heading = view.project_name.clone();
                        let count = view.words.len();
                        view! {
                            <h2>{heading}</h2>
                            <p class="hint">{format!("{when} · {count} words")}</p>
                            <WordTable words=view.words />
                            <div class="row">
                                <button on:click=move |_| {
                                    set_screen.set(Screen::Loads(Some(for_loads.clone())))
                                }>"All loads"</button>
                                <button on:click=move |_| {
                                    set_screen.set(Screen::Dictionary(for_dictionary.clone()))
                                }>"Project dictionary"</button>
                            </div>
                        }
                            .into_any()
                    }
                }
            }}
        </div>
    }
}
