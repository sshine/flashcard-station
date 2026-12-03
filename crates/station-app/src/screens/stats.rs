//! The statistics page: totals, each project's progress, reviews per day and
//! the streak they make.

use leptos::prelude::*;

use crate::api::{self, Statistics};
use crate::app::Screen;
use crate::screens::Header;

#[component]
pub fn Stats(set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (stats, set_stats) = signal(Option::<Statistics>::None);
    let (error, set_error) = signal(String::new());

    leptos::task::spawn_local(async move {
        match api::get::<Statistics>("/api/stats").await {
            Ok(snapshot) => set_stats.set(Some(snapshot)),
            Err(err) => set_error.set(err),
        }
    });

    view! {
        <div class="screen">
            <Header title="Statistics" set_screen />
            {move || {
                match stats.get() {
                    None => {
                        let message = error.get();
                        (!message.is_empty())
                            .then(|| view! { <p class="error">{message}</p> })
                            .into_any()
                    }
                    Some(stats) => {
                        let totals = stats.totals;
                        let streak = stats.streak;
                        let daily = stats.daily;
                        let max = daily.iter().map(|day| day.reviews).max().unwrap_or(0).max(1);
                        let bars = daily
                            .iter()
                            .map(|day| {
                                let height = day.reviews * 100 / max;
                                view! {
                                    <span
                                        class="bar"
                                        style=format!("height: {height}%")
                                        title=format!("{}: {} reviews", day.date, day.reviews)
                                    ></span>
                                }
                            })
                            .collect::<Vec<_>>();
                        let cells = daily
                            .iter()
                            .map(|day| {
                                let level = match day.reviews {
                                    0 => 0,
                                    1..=2 => 1,
                                    3..=5 => 2,
                                    _ => 3,
                                };
                                view! {
                                    <span
                                        class=format!("cell level-{level}")
                                        title=format!("{}: {} reviews", day.date, day.reviews)
                                    ></span>
                                }
                            })
                            .collect::<Vec<_>>();
                        let rows = stats
                            .projects
                            .into_iter()
                            .map(|project| {
                                view! {
                                    <tr>
                                        <td>{project.name}</td>
                                        <td class="count">{project.words.to_string()}</td>
                                        <td class="count">{project.trained.to_string()}</td>
                                        <td class="count">
                                            {project.unencountered.to_string()}
                                        </td>
                                    </tr>
                                }
                            })
                            .collect::<Vec<_>>();
                        view! {
                            <div class="totals">
                                <div class="total">
                                    <span class="number">{totals.reviews.to_string()}</span>
                                    <span class="label">"reviews"</span>
                                </div>
                                <div class="total">
                                    <span class="number">{totals.trained.to_string()}</span>
                                    <span class="label">"words trained"</span>
                                </div>
                                <div class="total">
                                    <span class="number">{totals.words.to_string()}</span>
                                    <span class="label">"words harvested"</span>
                                </div>
                                <div class="total">
                                    <span class="number">{totals.due.to_string()}</span>
                                    <span class="label">"due now"</span>
                                </div>
                                <div class="total">
                                    <span class="number">{streak.current.to_string()}</span>
                                    <span class="label">"day streak"</span>
                                </div>
                            </div>

                            <h2>"Projects"</h2>
                            <table class="words">
                                <thead>
                                    <tr>
                                        <th>"Project"</th>
                                        <th>"Words"</th>
                                        <th>"Trained"</th>
                                        <th>"Incoming"</th>
                                    </tr>
                                </thead>
                                <tbody>{rows}</tbody>
                            </table>

                            <h2>"Reviews per day"</h2>
                            <div class="bars">{bars}</div>

                            <h2>"Streak calendar"</h2>
                            <p class="hint">
                                {format!(
                                    "{} days now · longest {} days",
                                    streak.current, streak.longest,
                                )}
                            </p>
                            <div class="calendar">{cells}</div>
                        }
                            .into_any()
                    }
                }
            }}
        </div>
    }
}
