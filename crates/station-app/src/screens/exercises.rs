//! Exercises: pick a project, see its generated sets, choose hard words to
//! generate a new set for, and work through the resulting page. The model
//! never runs on this screen — it only displays artifacts that were stored
//! when the set was generated.

use std::collections::HashSet;
use std::sync::Arc;

use leptos::prelude::*;

use crate::api::{
    self, ComplexWord, ExerciseBundle, ExerciseCharacter, ExerciseSentence, ExerciseSet,
    ExerciseSetView, ExerciseWord, Project,
};
use crate::app::Screen;
use crate::screens::Header;
use crate::timer::sleep_ms;

/// The Exercises tab's entry: choose a project.
#[component]
pub fn ExerciseProjects(set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (projects, set_projects) = signal(Vec::<Project>::new());
    let (error, set_error) = signal(String::new());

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
                    <Header title="Exercises" set_screen />
                    <p class="error">{move || error.get()}</p>
                </div>
            }
            .into_any();
        }
        if list.is_empty() {
            return view! {
                <div class="screen">
                    <Header title="Exercises" set_screen />
                    <p class="hint">"No projects yet. Create one in the settings."</p>
                </div>
            }
            .into_any();
        }
        view! {
            <div class="screen">
                <Header title="Exercises" set_screen />
                <p class="hint">"Pick a project to practise its hard words."</p>
                <div class="picker">
                    {list
                        .into_iter()
                        .map(|project| {
                            view! {
                                <button
                                    class="project"
                                    on:click=move |_| {
                                        set_screen.set(Screen::Exercises(Some(project.clone())))
                                    }
                                >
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

/// One project's exercise home: existing sets and the door to generate more.
#[component]
pub fn ProjectExercises(project: Project, set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (sets, set_sets) = signal(Vec::<ExerciseSet>::new());
    let (loaded, set_loaded) = signal(false);
    let (error, set_error) = signal(String::new());
    let project_id = project.id.clone();
    leptos::task::spawn_local(async move {
        match api::get::<Vec<ExerciseSet>>(&format!("/api/projects/{project_id}/exercise-sets"))
            .await
        {
            Ok(list) => {
                set_sets.set(list);
                set_loaded.set(true);
            }
            Err(err) => set_error.set(err),
        }
    });

    let for_generate = project.clone();

    move || {
        let name = project.name.clone();
        let for_generate = for_generate.clone();
        view! {
            <div class="screen">
                <Header title="Exercises" set_screen />
                <h2>{name}</h2>
                <p class="error">{move || error.get()}</p>
                <div class="row">
                    <button
                        class="primary"
                        on:click=move |_| {
                            set_screen.set(Screen::ExerciseGenerate(for_generate.clone()))
                        }
                    >
                        "Generate more exercises"
                    </button>
                    <button on:click=move |_| set_screen.set(Screen::Exercises(None))>
                        "Back"
                    </button>
                </div>
                {move || {
                    if !loaded.get() {
                        return view! { <p class="loading">"Loading…"</p> }.into_any();
                    }
                    let list = sets.get();
                    if list.is_empty() {
                        return view! {
                            <p class="hint">
                                "No exercise sets yet. Generate one from the words you keep failing."
                            </p>
                        }
                        .into_any();
                    }
                    view! {
                        <ul class="exercise-sets">
                            {list
                                .into_iter()
                                .map(|set| {
                                    let id = set.id.clone();
                                    let status = set.status.clone();
                                    let phase = set.phase.clone();
                                    let words = set.word_count;
                                    let note = set.note.clone().unwrap_or_default();
                                    let error = set.error.clone().unwrap_or_default();
                                    let created = set.created_at.get(0..10).unwrap_or("").to_owned();
                                    let label = set_status_label(&status, &phase);
                                    let detail = if !note.is_empty() {
                                        note
                                    } else if !error.is_empty() {
                                        error
                                    } else {
                                        String::new()
                                    };
                                    view! {
                                        <li class="exercise-set-row">
                                            <button
                                                class="exercise-set-open"
                                                on:click=move |_| {
                                                    set_screen.set(Screen::ExerciseSet(id.clone()))
                                                }
                                            >
                                                <span class="exercise-set-when">{created}</span>
                                                <span class="exercise-set-words">
                                                    {format!("{words} words")}
                                                </span>
                                                <span class=format!("exercise-set-status {status}")>
                                                    {label}
                                                </span>
                                                <span class="exercise-set-note">{detail}</span>
                                            </button>
                                        </li>
                                    }
                                })
                                .collect::<Vec<_>>()}
                        </ul>
                    }
                    .into_any()
                }}
            </div>
        }
    }
}

fn set_status_label(status: &str, phase: &str) -> String {
    match (status, phase) {
        ("done", _) => "Ready".to_owned(),
        ("failed", _) => "Failed".to_owned(),
        ("running", "complex") => "Finding word complexes…".to_owned(),
        ("running", "sentences") => "Writing sentences…".to_owned(),
        ("running", _) => "Working…".to_owned(),
        _ => "Queued…".to_owned(),
    }
}

/// The word picker: reviewed words of a project, hardest first, with their
/// latest ratings drawn as coloured squares.
#[component]
pub fn GenerateExercises(project: Project, set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (words, set_words) = signal(Option::<Vec<ExerciseWord>>::None);
    let (selected, set_selected) = signal(HashSet::<String>::new());
    let (tiers, set_tiers) = signal(HashSet::<i16>::new());
    let (submitting, set_submitting) = signal(false);
    let (error, set_error) = signal(String::new());
    let project_id = project.id.clone();
    leptos::task::spawn_local(async move {
        match api::get::<Vec<ExerciseWord>>(&format!("/api/projects/{project_id}/exercise-words"))
            .await
        {
            Ok(list) => set_words.set(Some(list)),
            Err(err) => set_error.set(err),
        }
    });

    let submit = {
        let project_id = project.id.clone();
        move |_| {
            let chosen = selected.get_untracked();
            // Keep the picker's hardest-first order rather than the hash set's.
            let ids: Vec<String> = words
                .get_untracked()
                .unwrap_or_default()
                .into_iter()
                .map(|word| word.word_id)
                .filter(|id| chosen.contains(id))
                .collect();
            if ids.is_empty() || submitting.get_untracked() {
                return;
            }
            set_submitting.set(true);
            set_error.set(String::new());
            let path = format!("/api/projects/{project_id}/exercise-sets");
            let body = serde_json::json!({ "word_ids": ids }).to_string();
            leptos::task::spawn_local(async move {
                match api::post::<ExerciseSet>(&path, &body).await {
                    Ok(set) => set_screen.set(Screen::ExerciseSet(set.id)),
                    Err(err) => {
                        set_error.set(err);
                        set_submitting.set(false);
                    }
                }
            });
        }
    };
    let submit_for_button = submit.clone();
    let for_back = project.clone();

    move || {
        let name = project.name.clone();
        let submit_button = submit_for_button.clone();
        let for_back = for_back.clone();
        view! {
            <div class="screen exercise-picker-screen">
                <Header title="Exercises" set_screen />
                <h2>{format!("Generate exercises — {name}")}</h2>
                <p class="hint">
                    "Words with at least one rating, hardest first. Squares are your latest \
                     ratings, newest first: red Again, amber Hard, green Good, blue Easy. \
                     The checkboxes above the list pick every word with that rating among \
                     those latest squares."
                </p>
                <p class="error">{move || error.get()}</p>
                {move || match words.get() {
                    None => view! { <p class="loading">"Loading…"</p> }.into_any(),
                    Some(list) if list.is_empty() => {
                        view! {
                            <p class="hint">
                                "No reviewed words yet. Train some cards first; exercises are for \
                                 words that have failed."
                            </p>
                        }
                        .into_any()
                    }
                    Some(list) => {
                        let selected_now = selected.get();
                        let submit_button = submit_button.clone();
                        let for_back = for_back.clone();
                        let tier_picker = [1i16, 2, 3, 4]
                            .into_iter()
                            .map(|rating| {
                                let ids = tier_word_ids(&list, rating);
                                let ids_for_partial = ids.clone();
                                let disabled = ids.is_empty();
                                let class = rating_class(rating);
                                let label = tier_label(rating);
                                let rating_for_change = rating;
                                view! {
                                    <label class="tier-choice">
                                        <input
                                            type="checkbox"
                                            disabled=disabled
                                            prop:checked=move || {
                                                tiers.get().contains(&rating_for_change)
                                            }
                                            prop:indeterminate=move || {
                                                let current = selected.get();
                                                ids_for_partial.iter().any(|id| current.contains(id))
                                                    && !ids_for_partial
                                                        .iter()
                                                        .all(|id| current.contains(id))
                                            }
                                            on:change=move |ev| {
                                                let turn_on = event_target_checked(&ev);
                                                let words_now =
                                                    words.get_untracked().unwrap_or_default();
                                                let tier = tier_word_ids(&words_now, rating_for_change);
                                                if turn_on {
                                                    set_tiers
                                                        .update(|active| {
                                                            active.insert(rating_for_change);
                                                        });
                                                    set_selected.update(|set| set.extend(tier));
                                                } else {
                                                    // Additive tiers: removing one rating
                                                    // unselects only words no other checked
                                                    // tier still claims.
                                                    let kept: HashSet<String> = tiers
                                                        .get_untracked()
                                                        .into_iter()
                                                        .filter(|other| *other != rating_for_change)
                                                        .flat_map(|other| {
                                                            tier_word_ids(&words_now, other)
                                                        })
                                                        .collect();
                                                    set_tiers
                                                        .update(|active| {
                                                            active.remove(&rating_for_change);
                                                        });
                                                    set_selected
                                                        .update(|set| {
                                                            for id in &tier {
                                                                if !kept.contains(id) {
                                                                    set.remove(id);
                                                                }
                                                            }
                                                        });
                                                }
                                            }
                                        />
                                        <span class=format!("rating-square {class}") aria-hidden="true"></span>
                                        <span>{label}</span>
                                    </label>
                                }
                            })
                            .collect::<Vec<_>>();
                        view! {
                            <div
                                class="exercise-tier-picker"
                                role="group"
                                aria-label="Select all words by recent rating"
                            >
                                <span class="tier-picker-label">"Select all:"</span>
                                {tier_picker}
                            </div>
                            <ul class="exercise-word-picker">
                                {list
                                    .into_iter()
                                    .map(|word| {
                                        let word_id = word.word_id.clone();
                                        let id_for_checked = word_id.clone();
                                        let id_for_change = word_id.clone();
                                        let hanzi = word.hanzi.clone();
                                        let pinyin = word.pinyin.clone().unwrap_or_default();
                                        let gloss = word.gloss.clone().unwrap_or_default();
                                        let failure =
                                            format!("{:.0}% failed", word.failure_rate * 100.0);
                                        let reviews = format!("{} reviews", word.review_count);
                                        let squares = rating_squares(&word.recent_ratings);
                                        view! {
                                            <li class="exercise-word-choice">
                                                <label>
                                                    <input
                                                        type="checkbox"
                                                        prop:checked=move || {
                                                            selected.get().contains(&id_for_checked)
                                                        }
                                                        on:change=move |ev| {
                                                            let checked = event_target_checked(&ev);
                                                            let id = id_for_change.clone();
                                                            set_selected
                                                                .update(|set| {
                                                                    if checked {
                                                                        set.insert(id);
                                                                    } else {
                                                                        set.remove(&id);
                                                                    }
                                                                });
                                                        }
                                                    />
                                                    <span class="exercise-hanzi">{hanzi}</span>
                                                    <span class="exercise-pinyin">{pinyin}</span>
                                                    <span class="exercise-gloss">{gloss}</span>
                                                </label>
                                                <span class="rating-squares">{squares}</span>
                                                <span class="exercise-failure">
                                                    {format!("{failure} · {reviews}")}
                                                </span>
                                            </li>
                                        }
                                    })
                                    .collect::<Vec<_>>()}
                            </ul>
                            <div class="row">
                                <button
                                    class="primary"
                                    disabled=move || {
                                        selected.get().is_empty() || submitting.get()
                                    }
                                    on:click=submit_button
                                >
                                    {move || {
                                        let count = selected_now.len();
                                        if count == 0 {
                                            "Generate exercises".to_owned()
                                        } else {
                                            format!("Generate exercises ({count} words)")
                                        }
                                    }}
                                </button>
                                <button
                                    on:click=move |_| {
                                        set_screen
                                            .set(Screen::Exercises(Some(for_back.clone())))
                                    }
                                >
                                    "Back"
                                </button>
                            </div>
                        }
                        .into_any()
                    }
                }}
            </div>
        }
    }
}

fn rating_class(rating: i16) -> &'static str {
    match rating {
        1 => "again",
        2 => "hard",
        3 => "good",
        _ => "easy",
    }
}

fn rating_label(rating: i16) -> &'static str {
    match rating {
        1 => "Again",
        2 => "Hard",
        3 => "Good",
        _ => "Easy",
    }
}

fn tier_label(rating: i16) -> &'static str {
    match rating {
        1 => "Failed",
        2 => "Hard",
        3 => "Okay",
        _ => "Easy",
    }
}

/// The project words whose recent rating squares include this rating.
fn tier_word_ids(words: &[ExerciseWord], rating: i16) -> HashSet<String> {
    words
        .iter()
        .filter(|word| word.recent_ratings.contains(&rating))
        .map(|word| word.word_id.clone())
        .collect()
}

fn rating_squares(ratings: &[i16]) -> Vec<leptos::prelude::AnyView> {
    ratings
        .iter()
        .map(|&rating| {
            view! {
                <span
                    class=format!("rating-square {}", rating_class(rating))
                    title=rating_label(rating)
                    aria-label=rating_label(rating)
                ></span>
            }
            .into_any()
        })
        .collect()
}

/// One generated set: a page per target word with its word complex and the
/// shuffle-and-rebuild sentence. Polls while the worker is still generating.
#[component]
pub fn ExerciseSetPage(set_id: String, set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (view, set_view) = signal(Option::<ExerciseSetView>::None);
    let (project, set_project) = signal(Option::<Project>::None);
    let (error, set_error) = signal(String::new());

    let path = format!("/api/exercise-sets/{set_id}");
    leptos::task::spawn_local(async move {
        loop {
            match api::get::<ExerciseSetView>(&path).await {
                Ok(v) => {
                    let status = v.set.status.clone();
                    set_view.set(Some(v));
                    if status == "queued" || status == "running" {
                        sleep_ms(1_000).await;
                        continue;
                    }
                    break;
                }
                Err(err) => {
                    set_error.set(err);
                    break;
                }
            }
        }
        // Resolve the project so Back and "Generate more" land on its page.
        if let Ok(projects) = api::get::<Vec<Project>>("/api/projects").await
            && let Some(v) = view.get_untracked()
        {
            let project_id = v.set.project_id.clone();
            if let Some(found) = projects.into_iter().find(|p| p.id == project_id) {
                set_project.set(Some(found));
            }
        }
    });

    move || {
        if !error.get().is_empty() {
            return view! {
                <div class="screen">
                    <Header title="Exercises" set_screen />
                    <p class="error">{move || error.get()}</p>
                </div>
            }
            .into_any();
        }
        let Some(current) = view.get() else {
            return view! {
                <div class="screen">
                    <Header title="Exercises" set_screen />
                    <p class="loading">"Loading…"</p>
                </div>
            }
            .into_any();
        };
        if current.set.status == "queued" || current.set.status == "running" {
            let message = set_status_label(&current.set.status, &current.set.phase);
            return view! {
                <div class="screen">
                    <Header title="Exercises" set_screen />
                    <h2>"Generating exercises"</h2>
                    <p class="loading">{message}</p>
                    <p class="hint">
                        "The page updates when the word complexes and sentences are stored."
                    </p>
                </div>
            }
            .into_any();
        }
        if current.set.status == "failed" {
            let message = current
                .set
                .error
                .clone()
                .unwrap_or_else(|| "exercise generation failed".to_owned());
            return view! {
                <div class="screen">
                    <Header title="Exercises" set_screen />
                    <p class="error">{message}</p>
                </div>
            }
            .into_any();
        }
        let note = current.set.note.clone().unwrap_or_default();
        let project_now = project.get();
        let back_project = project_now.clone();
        let back = move |_| set_screen.set(Screen::Exercises(back_project.clone()));
        let for_generate = project_now.clone();
        view! {
            <div class="screen">
                <Header title="Exercises" set_screen />
                <p class="hint">{note}</p>
                {current
                    .exercises
                    .into_iter()
                    .map(|bundle| view! { <ExerciseCard bundle=bundle /> })
                    .collect::<Vec<_>>()}
                <div class="row">
                    {move || {
                        let for_generate = for_generate.clone();
                        for_generate
                            .map(|p| {
                                view! {
                                    <button
                                        class="primary"
                                        on:click=move |_| {
                                            set_screen.set(Screen::ExerciseGenerate(p.clone()))
                                        }
                                    >
                                        "Generate more"
                                    </button>
                                }
                            })
                    }}
                    <button on:click=back>"Back"</button>
                </div>
            </div>
        }
        .into_any()
    }
}

#[component]
fn ExerciseCard(bundle: ExerciseBundle) -> impl IntoView {
    let hanzi = bundle.hanzi.clone();
    let pinyin = bundle.pinyin.clone().unwrap_or_default();
    let gloss = bundle.gloss.clone().unwrap_or_default();
    let target_hanzi = bundle.hanzi.clone();
    let complex = bundle.complex;
    let characters = bundle.characters;
    let sentence = bundle.sentence;
    view! {
        <section class="exercise-card">
            <h3>
                <span class="exercise-hanzi">{hanzi}</span>
                <span class="exercise-pinyin">{pinyin}</span>
                <span class="exercise-gloss">{gloss}</span>
            </h3>
            <div class="word-complex">
                <h4>"Word complex"</h4>
                {if complex.is_empty() {
                    view! {
                        <p class="hint">
                            "No auxiliary words were found for this word yet."
                        </p>
                    }
                    .into_any()
                } else {
                    let target = target_hanzi.clone();
                    view! {
                        <ul class="complex-list">
                            {complex
                                .into_iter()
                                .map(|word| {
                                    let target = target.clone();
                                    view! { <ComplexRow word=word target /> }
                                })
                                .collect::<Vec<_>>()}
                        </ul>
                    }
                    .into_any()
                }}
            </div>
            {if characters.is_empty() {
                view! { <div></div> }.into_any()
            } else {
                view! {
                    <div class="char-breakdown">
                        <h4>"How it is built"</h4>
                        <div class="character-grid">
                            {characters
                                .into_iter()
                                .map(|character| view! { <CharacterCard character /> })
                                .collect::<Vec<_>>()}
                        </div>
                    </div>
                }
                .into_any()
            }}
            {sentence
                .map(|sentence| {
                    view! { <RebuildExercise sentence=sentence /> }
                })}
        </section>
    }
}

#[component]
fn ComplexRow(word: ComplexWord, target: String) -> impl IntoView {
    let hanzi = word.hanzi.clone();
    let pinyin = word.pinyin.unwrap_or_default();
    let gloss = word.gloss.unwrap_or_default();
    let relation = word.relation.replace('-', " ");
    let reason = word.reason;
    let chars: Vec<_> = hanzi
        .chars()
        .map(|ch| {
            let shared = target.contains(ch);
            view! {
                <span class=if shared { "shared-char" } else { "plain-char" }>
                    {ch.to_string()}
                </span>
            }
        })
        .collect();
    view! {
        <li class="complex-word">
            <span class="complex-hanzi">{chars}</span>
            <span class="complex-pinyin">{pinyin}</span>
            <span class="complex-gloss">{gloss}</span>
            <span class="complex-relation">{relation}</span>
            <span class="complex-reason">{reason}</span>
        </li>
    }
}

#[component]
fn CharacterCard(character: ExerciseCharacter) -> impl IntoView {
    let symbol = character.character;
    let pinyin = character.pinyin.unwrap_or_default();
    let gloss = character.gloss.unwrap_or_default();
    let aid = character.memory_aid;
    let components = character.components;
    view! {
        <div class="character-card">
            <div class="character-big">{symbol.clone()}</div>
            <div class="character-pinyin">{pinyin}</div>
            <div class="character-gloss">{gloss}</div>
            {(!components.is_empty())
                .then(|| {
                    view! {
                        <ul class="component-chips">
                            {components
                                .into_iter()
                                .map(|component| {
                                    view! {
                                        <li class="component-chip">
                                            <span class="component-hanzi">
                                                {component.component}
                                            </span>
                                            <span class="component-kind">{component.kind}</span>
                                        </li>
                                    }
                                })
                                .collect::<Vec<_>>()}
                        </ul>
                    }
                })}
            <p class="memory-aid">{aid}</p>
        </div>
    }
}

/// Show a sentence, Shuffle, then rebuild it from the shuffled tiles.
#[component]
fn RebuildExercise(sentence: ExerciseSentence) -> impl IntoView {
    let parts = Arc::new(sentence.parts.clone());
    let target_text = Arc::new(sentence.sentence.clone());
    let translation = sentence.translation.clone();
    let (started, set_started) = signal(false);
    let (available, set_available) = signal(Vec::<usize>::new());
    let (placed, set_placed) = signal(Vec::<usize>::new());
    let (message, set_message) = signal(String::new());
    let (correct, set_correct) = signal(false);

    let shuffle = {
        let parts = parts.clone();
        move |_| {
            let mut order: Vec<usize> = (0..parts.len()).collect();
            let n = order.len();
            for i in (1..n).rev() {
                let j = (js_sys::Math::random() * (i + 1) as f64).floor() as usize;
                order.swap(i, j.min(i));
            }
            if order.len() > 1 && order.iter().enumerate().all(|(i, &v)| i == v) {
                order.rotate_left(1);
            }
            set_available.set(order);
            set_placed.set(Vec::new());
            set_message.set(String::new());
            set_correct.set(false);
            set_started.set(true);
        }
    };

    let place = {
        let parts = parts.clone();
        let target_text = target_text.clone();
        move |index: usize| {
            if correct.get_untracked() {
                return;
            }
            if placed.get_untracked().contains(&index) {
                return;
            }
            set_available.update(|avail| {
                if let Some(pos) = avail.iter().position(|&i| i == index) {
                    avail.remove(pos);
                }
            });
            let mut now = placed.get_untracked();
            now.push(index);
            if now.len() == parts.len() {
                let built: String = now.iter().map(|&i| parts[i].as_str()).collect();
                if built == *target_text {
                    set_message.set("Correct!".to_owned());
                    set_correct.set(true);
                } else {
                    set_message.set("Not quite — undo a tile and try again.".to_owned());
                }
            }
            set_placed.set(now);
        }
    };

    let undo = move |_| {
        let mut now = placed.get_untracked();
        if let Some(index) = now.pop() {
            set_available.update(|avail| avail.push(index));
            set_placed.set(now);
            set_message.set(String::new());
            set_correct.set(false);
        }
    };

    let shuffle_button = shuffle.clone();
    let shuffle_again = shuffle.clone();
    let for_placed = parts.clone();
    let for_available = parts.clone();

    view! {
        <div class="rebuild-exercise">
            <h4>"Rebuild the sentence"</h4>
            {move || {
                if !started.get() {
                    view! {
                        <div class="sentence-source">
                            <p class="sentence-text">{(*target_text).clone()}</p>
                            <p class="sentence-translation">{translation.clone()}</p>
                            <button class="primary" on:click=shuffle_button.clone()>
                                "Shuffle"
                            </button>
                        </div>
                    }
                    .into_any()
                } else {
                    let placed_now = placed.get();
                    let available_now = available.get();
                    let place = place.clone();
                    let for_placed = for_placed.clone();
                    let for_available = for_available.clone();
                    view! {
                        <div class="sentence-rebuild">
                            <p class="sentence-translation">{translation.clone()}</p>
                            <div class="sentence-built" aria-label="Your sentence">
                                {placed_now
                                    .iter()
                                    .map(|&index| {
                                        view! {
                                            <span class="sentence-tile placed">
                                                {for_placed[index].clone()}
                                            </span>
                                        }
                                    })
                                    .collect::<Vec<_>>()}
                            </div>
                            <div class="sentence-tray">
                                {available_now
                                    .into_iter()
                                    .map(|index| {
                                        let place = place.clone();
                                        let text = for_available[index].clone();
                                        view! {
                                            <button
                                                class="sentence-tile"
                                                on:click=move |_| place(index)
                                            >
                                                {text}
                                            </button>
                                        }
                                    })
                                    .collect::<Vec<_>>()}
                            </div>
                            <p class=move || {
                                if message.get().is_empty() {
                                    "message".to_owned()
                                } else if correct.get() {
                                    "message correct".to_owned()
                                } else {
                                    "message wrong".to_owned()
                                }
                            }>
                                {move || message.get()}
                            </p>
                            <div class="row">
                                <button on:click=undo>"Undo"</button>
                                <button on:click=shuffle_again.clone()>"Shuffle again"</button>
                            </div>
                        </div>
                    }
                    .into_any()
                }
            }}
        </div>
    }
}
