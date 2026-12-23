//! The settings screen: the card checkboxes, and the project manager —
//! create, rename, delete. There is no default project: the paste screen
//! makes the person choose every time.

use leptos::prelude::*;

use crate::api::{self, Project};
use crate::app::Screen;
use crate::screens::Header;
use crate::settings::{Conversion, SESSION_SIZES, SentenceGranularity, Settings};

/// The settings.
#[component]
pub fn SettingsScreen(
    set_screen: WriteSignal<Screen>,
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
) -> impl IntoView {
    // One closure per checkbox: the update runs synchronously, so the value
    // read back afterwards is the saved state.
    let toggle_pinyin = move |_| {
        set_settings.update(|value| value.show_pinyin = !value.show_pinyin);
        settings.get_untracked().save();
    };
    let toggle_definition = move |_| {
        set_settings.update(|value| value.show_definition = !value.show_definition);
        settings.get_untracked().save();
    };
    let toggle_hints = move |_| {
        set_settings.update(|value| value.show_hints = !value.show_hints);
        settings.get_untracked().save();
    };
    let choose_conversion = move |conversion: Conversion| {
        set_settings.update(|value| value.conversion = conversion);
        settings.get_untracked().save();
    };
    let choose_granularity = move |granularity: SentenceGranularity| {
        set_settings.update(|value| value.sentence_granularity = granularity);
        settings.get_untracked().save();
    };

    // The project manager. The server already speaks CRUD under /api/projects;
    // this is the screen that finally says it aloud.
    let (projects, set_projects) = signal(Vec::<Project>::new());
    let (error, set_error) = signal(String::new());
    // The id of the project being renamed, and the draft in its input.
    let (editing, set_editing) = signal(String::new());
    let (draft, set_draft) = signal(String::new());
    let (new_name, set_new_name) = signal(String::new());

    // Signal setters are Copy, so this closure is too: callable once here
    // and from every button that needs the list again.
    let reload = move || {
        leptos::task::spawn_local(async move {
            match api::get::<Vec<Project>>("/api/projects").await {
                Ok(list) => set_projects.set(list),
                Err(err) => set_error.set(err),
            }
        });
    };
    reload();

    let create = move |_| {
        let name = new_name.get_untracked().trim().to_owned();
        if name.is_empty() {
            set_error.set("a project needs a name".to_owned());
            return;
        }
        let body = serde_json::json!({ "name": name }).to_string();
        leptos::task::spawn_local(async move {
            match api::post::<Project>("/api/projects", &body).await {
                Ok(_) => {
                    set_new_name.set(String::new());
                    set_error.set(String::new());
                    reload();
                }
                Err(err) => set_error.set(err),
            }
        });
    };

    let save_rename = move |_| {
        let id = editing.get_untracked();
        if id.is_empty() {
            return;
        }
        let name = draft.get_untracked().trim().to_owned();
        let body = serde_json::json!({ "name": name }).to_string();
        leptos::task::spawn_local(async move {
            match api::patch::<Project>(&format!("/api/projects/{id}"), &body).await {
                Ok(_) => {
                    set_editing.set(String::new());
                    set_error.set(String::new());
                    reload();
                }
                Err(err) => set_error.set(err),
            }
        });
    };

    let remove = move |id: String| {
        leptos::task::spawn_local(async move {
            match api::delete(&format!("/api/projects/{id}")).await {
                Ok(()) => {
                    set_error.set(String::new());
                    reload();
                }
                Err(err) => set_error.set(err),
            }
        });
    };

    let list = move || projects.get();

    view! {
        <div class="screen">
            <Header title="Settings" set_screen />
            <div class="settings">
                <div class="toggles">
                    <label>
                        <input
                            type="checkbox"
                            prop:checked=move || settings.get().show_pinyin
                            on:change=toggle_pinyin
                        />
                        " Show pinyin"
                    </label>
                    <label>
                        <input
                            type="checkbox"
                            prop:checked=move || settings.get().show_definition
                            on:change=toggle_definition
                        />
                        " Show definition"
                    </label>
                    <label>
                        <input
                            type="checkbox"
                            prop:checked=move || settings.get().show_hints
                            on:change=toggle_hints
                        />
                        " Show a hint button on each card"
                    </label>
                    <label>
                        "Cards per set "
                        <select on:change=move |event| {
                            let size = event_target_value(&event).parse::<i64>().unwrap_or(20);
                            set_settings.update(|value| value.session_size = size);
                            settings.get_untracked().save();
                        }>
                            {SESSION_SIZES
                                .iter()
                                .map(|size| {
                                    let size = *size;
                                    view! {
                                        <option
                                            value=size.to_string()
                                            selected=move || settings.get().session_size == size
                                        >
                                            {size.to_string()}
                                        </option>
                                    }
                                })
                                .collect::<Vec<_>>()}
                        </select>
                    </label>
                </div>

                // The conversion is a property of the paste, not the card:
                // the model normalizes the text before it is indexed.
                <fieldset class="conversion">
                    <legend>"Conversion"</legend>
                    <label>
                        <input
                            type="radio"
                            name="conversion"
                            prop:checked=move || settings.get().conversion == Conversion::Simplified
                            on:change=move |_| choose_conversion(Conversion::Simplified)
                        />
                        " Prefer Simplified"
                    </label>
                    <label>
                        <input
                            type="radio"
                            name="conversion"
                            prop:checked=move || settings.get().conversion == Conversion::Traditional
                            on:change=move |_| choose_conversion(Conversion::Traditional)
                        />
                        " Prefer Traditional"
                    </label>
                    <label>
                        <input
                            type="radio"
                            name="conversion"
                            prop:checked=move || settings.get().conversion == Conversion::Any
                            on:change=move |_| choose_conversion(Conversion::Any)
                        />
                        " Use any input"
                    </label>
                </fieldset>
                <p class="hint">
                    "Conversion applies to the next paste: the model rewrites the text \
                     into the chosen script before it is indexed."
                </p>

                <fieldset class="sentence-granularity-setting">
                    <legend>"Sentence rebuild tiles"</legend>
                    {SentenceGranularity::ALL
                        .into_iter()
                        .map(|granularity| {
                            view! {
                                <label>
                                    <input
                                        type="radio"
                                        name="sentence-granularity"
                                        prop:checked=move || {
                                            settings.get().sentence_granularity == granularity
                                        }
                                        on:change=move |_| choose_granularity(granularity)
                                    />
                                    " "
                                    {granularity.label()}
                                    <span class="hint">
                                        {format!(" — {}", granularity.description())}
                                    </span>
                                </label>
                            }
                        })
                        .collect::<Vec<_>>()}
                </fieldset>
                <p class="hint">
                    "The default number of tiles in Rebuild the sentence. Punctuation \
                     always stays fixed, and each sentence can also be switched on its card."
                </p>

                <h2>"Projects"</h2>
                <ul class="projects">
                    // A closure, not a call: the projects arrive after the
                    // first render, and a static child keeps the empty list.
                    {move || {
                        list()
                            .into_iter()
                            .map(|project| {
                                let id = project.id.clone();
                                let name = project.name.clone();
                                // Rebuilt whenever the editing signal moves,
                                // so the row swaps between name and input.
                                move || {
                                    let id = id.clone();
                                    let name = name.clone();
                                    if editing.get() == id {
                                    view! {
                                        <li class="project-row">
                                            <input
                                                class="project-edit"
                                                prop:value=move || draft.get()
                                                on:input=move |event| {
                                                    set_draft.set(event_target_value(&event));
                                                }
                                            />
                                            <button on:click=save_rename>"save"</button>
                                            <button on:click=move |_| set_editing.set(String::new())>
                                                "cancel"
                                            </button>
                                        </li>
                                    }
                                        .into_any()
                                } else {
                                    let rename_id = id.clone();
                                    let rename_name = name.clone();
                                    let delete_id = id.clone();
                                    view! {
                                        <li class="project-row">
                                            <span class="project-name">{name.clone()}</span>
                                            <button on:click=move |_| {
                                                set_editing.set(rename_id.clone());
                                                set_draft.set(rename_name.clone());
                                            }>"rename"</button>
                                            <button on:click=move |_| remove(delete_id.clone())>
                                                "delete"
                                            </button>
                                        </li>
                                    }
                                        .into_any()
                                }
                            }
                        })
                        .collect::<Vec<_>>()
                    }}
                </ul>
                <div class="project-new">
                    <input
                        class="project-edit"
                        placeholder="new project name"
                        prop:value=move || new_name.get()
                        on:input=move |event| {
                            set_new_name.set(event_target_value(&event));
                        }
                    />
                    <button on:click=create>"add"</button>
                </div>
                <p class="hint">
                    "The paste screen asks which project every time: a paste never \
                     lands somewhere by default."
                </p>
                {move || {
                    let error = error.get();
                    (!error.is_empty()).then(|| view! { <p class="error">{error}</p> })
                }}
            </div>
        </div>
    }
}
