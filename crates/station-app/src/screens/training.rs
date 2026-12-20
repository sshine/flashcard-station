//! The flashcard screen: a hanzi on the front, the flip, four buttons.

use leptos::prelude::*;

use card_rs::Variant;
use card_rs::leptos::{Card, Content, Footer, Header as PanelHeader, Title};

use crate::api::{self, Card, HelperCard, HelperSet, Project, Queue, ReviewOutcome};
use crate::app::Screen;
use crate::screens::Header;
use crate::settings::Settings;
use crate::timer::sleep_ms;

/// How long the card takes to turn, matching `transition: transform 0.5s`
/// on `.card3d .face` in web/style.css. The next card's words must not land
/// until it has finished, or they appear on the back mid-flip.
const FLIP_MS: f64 = 500.0;

/// One training session in one project.
#[component]
pub fn Training(
    project: Project,
    set_screen: WriteSignal<Screen>,
    settings: ReadSignal<Settings>,
    set_settings: WriteSignal<Settings>,
) -> impl IntoView {
    let (cards, set_cards) = signal(Vec::<Card>::new());
    let (helpers, set_helpers) = signal(Vec::<HelperCard>::new());
    // The card whose helpers are loaded or loading; a re-render must not
    // fetch the same card again.
    let (helpers_for, set_helpers_for) = signal(String::new());
    // The hint is never shown unasked: the button flips this open for the
    // card on the table, and the next card starts closed again.
    let (hint_open, set_hint_open) = signal(false);
    let (hint_loading, set_hint_loading) = signal(false);
    // The card the hint was first revealed on. One card counts once, however
    // often its hint is toggled afterwards.
    let (hinted_for, set_hinted_for) = signal(String::new());
    let (hints_used, set_hints_used) = signal(0usize);
    let (stats, set_stats) = signal(crate::api::Stats::default());
    let (position, set_position) = signal(0usize);
    let (flipped, set_flipped) = signal(false);
    // A rating is in flight and the card is turning back: a second click
    // would rate the next card with the current one's intent.
    let (advancing, set_advancing) = signal(false);
    let (loaded, set_loaded) = signal(false);
    let (reviewed, set_reviewed) = signal(0usize);
    // This set's answers, one counter per rating: Again, Hard, Good, Easy.
    let (tallies, set_tallies) = signal([0usize; 4]);
    let (error, set_error) = signal(String::new());

    // One set, loaded on mount and again by "Keep going!". The size comes
    // from the settings screen; the server fills it due cards first.
    let load = {
        let project_id = project.id.clone();
        Callback::new(move |_: ()| {
            let project_id = project_id.clone();
            let size = settings.get_untracked().session_size;
            set_loaded.set(false);
            set_error.set(String::new());
            set_cards.set(Vec::new());
            set_helpers.set(Vec::new());
            set_helpers_for.set(String::new());
            set_hint_open.set(false);
            set_hint_loading.set(false);
            set_hinted_for.set(String::new());
            set_hints_used.set(0);
            set_position.set(0);
            set_flipped.set(false);
            set_advancing.set(false);
            set_reviewed.set(0);
            set_tallies.set([0; 4]);
            leptos::task::spawn_local(async move {
                match api::get::<Queue>(&format!("/api/projects/{project_id}/queue?size={size}"))
                    .await
                {
                    Ok(queue) => {
                        // Due cards first, then the new words that fill the
                        // set: a session settles its debts before it
                        // introduces anything.
                        let mut session = queue.due;
                        session.extend(queue.new);
                        set_cards.set(session);
                        set_stats.set(queue.stats);
                        set_loaded.set(true);
                    }
                    Err(err) => set_error.set(err),
                }
            });
        })
    };
    load.run(());

    // The settings screen may change these mid-session; a back-and-forth
    // repains the card that is on the table.
    let _ = (settings.get(), set_settings);

    let total = move || cards.get().len();
    let current = move || cards.get().get(position.get()).cloned();
    let finished = move || loaded.get() && position.get() >= total();

    // The hint button: a read-only foothold, not a card. It only fetches when
    // the person asks, so a glance at the front never gives the answer away.
    let reveal = {
        let project_id = project.id.clone();
        move |_| {
            if hint_open.get_untracked() {
                set_hint_open.set(false);
                return;
            }
            let Some(card) = current() else {
                return;
            };
            set_hint_open.set(true);
            if hinted_for.get_untracked() != card.word_id {
                set_hinted_for.set(card.word_id.clone());
                set_hints_used.update(|used| *used += 1);
            }
            let dismissed = settings
                .get_untracked()
                .helper_choices
                .get(&card.word_id)
                .is_some_and(|choice| choice == "dismissed");
            if dismissed || helpers_for.get_untracked() == card.word_id {
                return;
            }
            set_helpers_for.set(card.word_id.clone());
            set_helpers.set(Vec::new());
            set_hint_loading.set(true);
            let project_id = project_id.clone();
            let word_id = card.word_id.clone();
            leptos::task::spawn_local(async move {
                let path = format!("/api/projects/{project_id}/words/{word_id}/helpers");
                if let Ok(set) = api::get::<HelperSet>(&path).await
                    && helpers_for.get_untracked() == word_id
                {
                    set_helpers.set(set.helpers);
                }
                if helpers_for.get_untracked() == word_id {
                    set_hint_loading.set(false);
                }
            });
        }
    };

    // A component's children are an FnOnce closure, which would otherwise
    // move the name out of the render closure's environment on every
    // render; one clone here, one clone per render, and both closures stay
    // callable.
    let project_name = project.name.clone();
    let project_for_exercises = project.clone();

    // One closure per button, fresh each render: signals are Copy, and the
    // one owned value — the project id — is shared behind an Rc so the
    // factory stays callable as many times as there are buttons.
    // Arc rather than Rc: a view must be Send, even one that only ever
    // renders in a browser.
    let project_id: std::sync::Arc<str> = std::sync::Arc::from(project.id.as_str());
    let rate = move |rating: &'static str| {
        let project_id = project_id.clone();
        let set_flipped = set_flipped;
        let set_position = set_position;
        let set_reviewed = set_reviewed;
        let set_error = set_error;
        let set_helpers = set_helpers;
        let set_helpers_for = set_helpers_for;
        let set_hint_open = set_hint_open;
        let set_hint_loading = set_hint_loading;
        move |_: leptos::ev::MouseEvent| {
            // One rating per card: a second click during the flip-back must
            // not rate the next card with this one's intent.
            if advancing.get_untracked() {
                return;
            }
            let Some(card) = cards.get().get(position.get()).cloned() else {
                return;
            };
            // Whether the back is showing decides whether the next card may
            // land yet: its words must not appear mid-flip.
            let was_flipped = flipped.get_untracked();
            let flip_started = js_sys::Date::now();
            // Which tally this answer lands in; the summary draws it.
            let tally = match rating {
                "again" => 0,
                "hard" => 1,
                "good" => 2,
                _ => 3,
            };
            set_advancing.set(true);
            if was_flipped {
                set_flipped.set(false);
            }
            let body = serde_json::json!({ "word_id": card.word_id, "rating": rating }).to_string();
            let project_id = project_id.to_string();
            leptos::task::spawn_local(async move {
                let path = format!("/api/projects/{project_id}/review");
                match api::post::<ReviewOutcome>(&path, &body).await {
                    // The outcome's interval is the scheduler's business;
                    // the session's is to move on — after the card has
                    // finished turning back, so this card's animation never
                    // shows the next card's back.
                    Ok(_) => {
                        if was_flipped {
                            let left = FLIP_MS - (js_sys::Date::now() - flip_started);
                            if left > 0.0 {
                                sleep_ms(left as i32).await;
                            }
                        }
                        set_position.update(|position| *position += 1);
                        set_reviewed.update(|reviewed| *reviewed += 1);
                        set_tallies.update(|tallies| tallies[tally] += 1);
                        // The hint belongs to the card that just left.
                        set_hint_open.set(false);
                        set_hint_loading.set(false);
                        set_helpers.set(Vec::new());
                        set_helpers_for.set(String::new());
                        set_advancing.set(false);
                    }
                    Err(err) => {
                        set_error.set(err);
                        set_advancing.set(false);
                    }
                }
            });
        }
    };

    let settings_now = move || settings.get();

    move || {
        let project_for_exercises = project_for_exercises.clone();
        if !error.get().is_empty() {
            return view! {
                <div class="screen">
                    <Header title="Training" set_screen />
                    <p class="error">{move || error.get()}</p>
                </div>
            }
            .into_any();
        }
        if finished() {
            let reviewed = reviewed.get_untracked();
            let hints = hints_used.get_untracked();
            // Children closures own what they capture; this clone is taken
            // per render so the render closure itself keeps nothing moved.
            let title_name = project_name.clone();
            let keep_going = load;
            return view! {
                <div class="screen">
                    <Header title="Training" set_screen />
                    <div class="summary">
                        <Card variant=Variant::Default>
                            <PanelHeader>
                                <Title>{title_name}</Title>
                            </PanelHeader>
                            <Content>
                                <p>
                                    {move || {
                                        if reviewed == 0 {
                                            "No incoming words.".to_owned()
                                        } else {
                                            format!("Reviewed {reviewed} cards. 到明天见！")
                                        }
                                    }}
                                </p>
                                // This set's answers, in the buttons' own
                                // colours: the shape of the session at a
                                // glance.
                                {move || {
                                    let counts = tallies.get();
                                    if reviewed == 0 {
                                        return None;
                                    }
                                    let max = counts.iter().copied().max().unwrap_or(0).max(1);
                                    let rows = [
                                        ("again", "Again"),
                                        ("hard", "Hard"),
                                        ("good", "Good"),
                                        ("easy", "Easy"),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(index, (class, label))| {
                                        view! {
                                            <div class="histogram-row">
                                                <span class="histogram-label">{label}</span>
                                                <span class="histogram-track">
                                                    <span
                                                        class=format!("histogram-fill {class}")
                                                        style=format!(
                                                            "width: {}%",
                                                            counts[index] * 100 / max,
                                                        )
                                                    ></span>
                                                </span>
                                                <span class="histogram-count">{counts[index]}</span>
                                            </div>
                                        }
                                    })
                                    .collect::<Vec<_>>();
                                    Some(view! { <div class="histogram">{rows}</div> })
                                }}
                                <p class="hint">
                                    {move || {
                                        let numbers = stats.get();
                                        format!(
                                            "{} words in the project, {} trained, {} still incoming.",
                                            numbers.words, numbers.reviews, numbers.due
                                        )
                                    }}
                                </p>
                                {(hints > 0)
                                    .then(|| {
                                        let noun = if hints == 1 { "hint" } else { "hints" };
                                        view! {
                                            <p class="hint">
                                                {format!("{hints} {noun} used this run.")}
                                            </p>
                                        }
                                    })}
                            </Content>
                            <Footer>
                                {move || {
                                    (reviewed > 0).then(|| {
                                        view! {
                                            <button
                                                class="primary"
                                                on:click=move |_| keep_going.run(())
                                            >
                                                "Keep going!"
                                            </button>
                                        }
                                    })
                                }}
                                <button
                                    on:click=move |_| {
                                        set_screen
                                            .set(Screen::Exercises(Some(project_for_exercises.clone())))
                                    }
                                >
                                    "Exercises"
                                </button>
                                <button on:click=move |_| set_screen.set(Screen::Paste)>
                                    "Paste something new"
                                </button>
                                <button on:click=move |_| set_screen.set(Screen::Projects)>
                                    "Back"
                                </button>
                            </Footer>
                        </Card>
                    </div>
                </div>
            }
            .into_any();
        }
        match current() {
            None => view! {
                <div class="screen">
                    <Header title="Training" set_screen />
                    <p class="loading">"Loading…"</p>
                </div>
            }
            .into_any(),
            Some(card) => {
                let settings_value = settings_now();
                view! {
                    <div class="screen">
                        <Header title="Training" set_screen />
                        <div class="progress">
                            {move || format!("{} / {}", position.get() + 1, total())}
                        </div>
                        <div
                            class="card3d"
                            class:flipped=move || flipped.get()
                            on:click=move |_| {
                                if !advancing.get_untracked() {
                                    set_flipped.update(|flipped| *flipped = !*flipped);
                                }
                            }
                        >
                            <div class="face front">
                                <span class="hanzi">{card.hanzi.clone()}</span>
                            </div>
                            <div class="face back">
                                <span class="hanzi">{card.hanzi.clone()}</span>
                                {settings_value.show_pinyin
                                    .then(|| view! {
                                        <span class="pinyin">
                                            {card.pinyin.clone().unwrap_or_default()}
                                        </span>
                                    })}
                                {settings_value.show_definition
                                    .then(|| view! {
                                        <div class="definition">
                                            {card.gloss.clone().unwrap_or_default()}
                                            {card.char_class.clone()
                                                .map(|class| view! { <span class="class">{class}</span> })
                                            }
                                            {card.hsk_level
                                                .map(|level| view! { <span class="hsk">{"HSK "}{level}</span> })
                                            }
                                        </div>
                                    })}
                            </div>
                        </div>
                        {settings_value.show_hints
                            .then(|| view! {
                                <div class="hint-button-row">
                                    <button
                                        class="hint-button"
                                        aria-expanded=move || hint_open.get().to_string()
                                        on:click=reveal.clone()
                                    >
                                        {move || {
                                            if hint_open.get() { "Hide hint" } else { "Show hint" }
                                        }}
                                    </button>
                                </div>
                            })}
                        {move || {
                            if !hint_open.get() {
                                return None;
                            }
                            let word_id = current().map(|card| card.word_id).unwrap_or_default();
                            let dismissed = settings
                                .get()
                                .helper_choices
                                .get(&word_id)
                                .is_some_and(|choice| choice == "dismissed");
                            let kept = settings
                                .get()
                                .helper_choices
                                .get(&word_id)
                                .is_some_and(|choice| choice == "kept");
                            let loading = hint_loading.get();
                            let list = helpers.get();
                            let has_hint = !dismissed && !list.is_empty();
                            let dismiss_id = word_id.clone();
                            let keep_id = word_id;
                            Some(view! {
                                <div class="training-helpers">
                                    <p class="helper-note">"Hint, not a card"</p>
                                    {if loading {
                                        view! { <p class="helper-empty">"Loading hint…"</p> }
                                            .into_any()
                                    } else if dismissed {
                                        view! {
                                            <p class="helper-empty">
                                                "This card's hint was dismissed."
                                            </p>
                                        }
                                            .into_any()
                                    } else if list.is_empty() {
                                        view! {
                                            <p class="helper-empty">
                                                "No hint for this card yet. It stands alone."
                                            </p>
                                        }
                                            .into_any()
                                    } else {
                                        view! {
                                            <ul class="helper-list">
                                                {list
                                                    .into_iter()
                                                    .map(|helper| {
                                                        view! {
                                                            <li class="helper">
                                                                <span class="helper-hanzi">{helper.hanzi}</span>
                                                                {helper
                                                                    .pinyin
                                                                    .map(|pinyin| view! { <span class="helper-pinyin">{pinyin}</span> })}
                                                                {helper
                                                                    .gloss
                                                                    .map(|gloss| view! { <span class="helper-gloss">{gloss}</span> })}
                                                                <span class="helper-kind">{helper.kind}</span>
                                                                <span class="helper-reason">{helper.reason}</span>
                                                            </li>
                                                        }
                                                    })
                                                    .collect::<Vec<_>>()}
                                            </ul>
                                        }
                                            .into_any()
                                    }}
                                    {has_hint
                                        .then(|| {
                                            view! {
                                                <div class="row">
                                                    <button on:click=move |_| {
                                                        set_settings.update(|value| {
                                                            value.helper_choices.insert(dismiss_id.clone(), "dismissed".to_owned());
                                                        });
                                                        settings.get_untracked().save();
                                                        set_helpers.set(Vec::new());
                                                        set_hint_open.set(false);
                                                    }>"Dismiss"</button>
                                                    <button on:click=move |_| {
                                                        set_settings.update(|value| {
                                                            value.helper_choices.insert(keep_id.clone(), "kept".to_owned());
                                                        });
                                                        settings.get_untracked().save();
                                                    }>{if kept { "Kept" } else { "Keep" }}</button>
                                                </div>
                                            }
                                        })}
                                </div>
                            })
                        }}
                        <p class="hint">{move || if flipped.get() { "How well did you know it?" } else { "Tap the card to flip" } }</p>
                        <div class="ratings">
                            <button class="rate again" disabled=move || advancing.get() on:click=rate("again")>"Again"</button>
                            <button class="rate hard" disabled=move || advancing.get() on:click=rate("hard")>"Hard"</button>
                            <button class="rate good" disabled=move || advancing.get() on:click=rate("good")>"Good"</button>
                            <button class="rate easy" disabled=move || advancing.get() on:click=rate("easy")>"Easy"</button>
                        </div>
                    </div>
                }
                .into_any()
            }
        }
    }
}

/// The project's numbers, for the summary card when a session quotes them.
#[allow(dead_code)]
fn quote(stats: &crate::api::Stats) -> String {
    format!(
        "{} words, {} cards, {} due",
        stats.words, stats.cards, stats.due
    )
}
