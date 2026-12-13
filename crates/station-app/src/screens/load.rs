//! One load's dictionary page: the words this paste brought in, the ways out
//! to its project, and the unload/restore switch.
//!
//! Unloading a load takes it out of the project's queue and dictionary without
//! deleting a word, a card or a review; the page keeps showing what the load
//! brought in, marked unloaded, and the button becomes the restore.

use leptos::prelude::*;

use crate::api::{self, LoadView};
use crate::app::Screen;
use crate::screens::{Header, WordTable};

#[component]
pub fn LoadPage(dump_id: String, set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (load, set_load) = signal(Option::<LoadView>::None);
    let (error, set_error) = signal(String::new());
    let (notice, set_notice) = signal(String::new());
    let (busy, set_busy) = signal(false);

    fetch(dump_id.clone(), set_load, set_error);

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
                        let change_id = dump_id.clone();
                        let change = move |unload: bool| {
                            let id = change_id.clone();
                            let action = if unload { "unload" } else { "restore" };
                            set_busy.set(true);
                            leptos::task::spawn_local(async move {
                                match api::post::<api::LoadChange>(
                                        &format!("/api/loads/{id}/{action}"),
                                        "",
                                    )
                                    .await
                                {
                                    Ok(change) => {
                                        let verb = if change.unloaded {
                                            "left"
                                        } else {
                                            "rejoined"
                                        };
                                        let counted = |n: i64, one: &str, many: &str| {
                                            format!("{n} {}", if n == 1 { one } else { many })
                                        };
                                        set_notice
                                            .set(
                                                format!(
                                                    "{} {}; {} and {} {} the queue.",
                                                    if change.unloaded { "Unloaded" } else { "Restored" },
                                                    counted(change.sentences, "line", "lines"),
                                                    counted(change.words, "word", "words"),
                                                    counted(change.cards, "card", "cards"),
                                                    verb,
                                                ),
                                            );
                                        fetch(id, set_load, set_error);
                                    }
                                    Err(err) => set_error.set(err),
                                }
                                set_busy.set(false);
                            });
                        };
                        let project = api::Project {
                            id: view.project_id.clone(),
                            name: view.project_name.clone(),
                            words: 0,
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
                        let unloaded = view.unloaded_at.is_some();
                        view! {
                            <h2>{heading}</h2>
                            <p class="hint">{format!("{when} · {count} words")}</p>
                            {unloaded
                                .then(|| {
                                    view! {
                                        <p class="badge unloaded">
                                            "Unloaded: its words are out of this project's queue \
                                             and dictionary."
                                        </p>
                                    }
                                })}
                            <WordTable words=view.words />
                            <div class="row">
                                <button on:click=move |_| {
                                    set_screen.set(Screen::Loads(Some(for_loads.clone())))
                                }>"All loads"</button>
                                <button on:click=move |_| {
                                    set_screen.set(Screen::Dictionary(for_dictionary.clone()))
                                }>"Project dictionary"</button>
                                <button
                                    class=if unloaded { "primary" } else { "" }
                                    disabled=move || busy.get()
                                    on:click=move |_| change(!unloaded)
                                >
                                    {if unloaded { "Restore" } else { "Unload" }}
                                </button>
                            </div>
                        }
                            .into_any()
                    }
                }
            }}
            {move || {
                let message = error.get();
                (!message.is_empty()).then(|| view! { <p class="error">{message}</p> })
            }}
            {move || {
                let message = notice.get();
                (!message.is_empty()).then(|| view! { <p class="hint">{message}</p> })
            }}
        </div>
    }
}

/// (Re)reads one load's page. A free function because the reload after an
/// unload and the first read share it, and the id is not a `Copy` signal.
fn fetch(dump_id: String, set_load: WriteSignal<Option<LoadView>>, set_error: WriteSignal<String>) {
    leptos::task::spawn_local(async move {
        match api::get::<LoadView>(&format!("/api/loads/{dump_id}")).await {
            Ok(view) => {
                set_load.set(Some(view));
                set_error.set(String::new());
            }
            Err(err) => set_error.set(err),
        }
    });
}
