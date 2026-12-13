//! The statistics page: totals, each project's progress, reviews per day and
//! the last two weeks of activity. The holdout section is a plain table:
//! rates, n, Wilson intervals and the effect size, with no chart dependency.

use leptos::prelude::*;

use crate::api::{self, HoldoutReport, Recall, Statistics};
use crate::app::Screen;
use crate::screens::Header;

/// A rate as a whole percentage. An absent rate is an em dash, never 0%.
fn percent(rate: f64) -> String {
    format!("{:.0}%", rate * 100.0)
}

/// `18/60 (30%)`, or an em dash when the arm has nothing.
fn recall_text(recall: Recall) -> String {
    match recall.rate {
        Some(rate) => format!("{}/{} ({})", recall.recalled, recall.n, percent(rate)),
        None => "—".to_owned(),
    }
}

/// The Wilson interval under a recall cell, empty when there is no estimate.
fn recall_interval(recall: Recall) -> String {
    match (recall.ci_low, recall.ci_high) {
        (Some(low), Some(high)) => format!("95% CI {}–{}", percent(low), percent(high)),
        _ => String::new(),
    }
}

/// A difference in percentage points, with its sign. Below the minimum sample
/// the server sends no difference and this prints an em dash.
fn difference_text(difference: Option<f64>) -> String {
    match difference {
        Some(value) if value > 0.0 => format!("+{value:.1} pp"),
        Some(value) => format!("{value:.1} pp"),
        None => "—".to_owned(),
    }
}

/// The difference's Newcombe interval and the standardized effect size
/// (Cohen's h), one line under the cell.
fn difference_detail(interval: &api::IntervalComparison) -> String {
    let Some(low) = interval.difference_ci_low_pp else {
        return String::new();
    };
    let Some(high) = interval.difference_ci_high_pp else {
        return String::new();
    };
    match interval.cohens_h {
        Some(h) => format!("95% CI {low:+.1} to {high:+.1} pp · h {h:+.2}"),
        None => format!("95% CI {low:+.1} to {high:+.1} pp"),
    }
}

/// The holdout table, or the reason it has no rows to compare yet.
fn holdout_section(report: HoldoutReport) -> impl IntoView {
    let pool_line = match &report.algorithm {
        Some(algorithm) => format!(
            "{} held-out words · {} contaminated · pool drawn under {algorithm} · primary endpoint day {}",
            report.pool_size, report.contaminated, report.primary_day,
        ),
        None => format!(
            "{} held-out words · {} contaminated · primary endpoint day {}",
            report.pool_size, report.contaminated, report.primary_day,
        ),
    };
    let segments = (report.probe_algorithms.len() > 1).then(|| {
        format!(
            "probes span {} algorithm versions; a version change starts a new segment and the segments must not be pooled",
            report.probe_algorithms.len(),
        )
    });
    let rows = report
        .intervals
        .iter()
        .map(|interval| {
            view! {
                <tr class=if interval.enough { "" } else { "not-enough" }>
                    <td>{format!("day {}", interval.day)}</td>
                    <td class="count">
                        {recall_text(interval.holdout)}
                        <span class="ci">{recall_interval(interval.holdout)}</span>
                    </td>
                    <td class="count">
                        {recall_text(interval.trained)}
                        <span class="ci">{recall_interval(interval.trained)}</span>
                    </td>
                    <td class="count">
                        {difference_text(interval.difference_pp)}
                        <span class="ci">{difference_detail(interval)}</span>
                    </td>
                </tr>
            }
        })
        .collect::<Vec<_>>();
    view! {
        <div class="holdout-section">
            <h2>"Holdout evaluation"</h2>
            <p class="hint">{pool_line}</p>
            <p class="hint">{report.note}</p>
            {segments.map(|warning| view! { <p class="error">{warning}</p> })}
            <div class="holdout-wrap">
                <table class="holdout">
                    <thead>
                        <tr>
                            <th>"Interval"</th>
                            <th>"Held out"</th>
                            <th>"Trained"</th>
                            <th>"Difference"</th>
                        </tr>
                    </thead>
                    <tbody>{rows}</tbody>
                </table>
            </div>
            <p class="hint">
                "Held-out recall is the unconfounded measure; trained recall is descriptive, \
                 because the scheduler chose those cards. Difference is held out minus trained, \
                 and is association, not a causal estimate."
            </p>
        </div>
    }
}

#[component]
pub fn Stats(set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (stats, set_stats) = signal(Option::<Statistics>::None);
    let (error, set_error) = signal(String::new());
    let (holdout, set_holdout) = signal(Option::<HoldoutReport>::None);
    let (holdout_error, set_holdout_error) = signal(String::new());

    leptos::task::spawn_local(async move {
        match api::get::<Statistics>("/api/stats").await {
            Ok(snapshot) => set_stats.set(Some(snapshot)),
            Err(err) => set_error.set(err),
        }
        match api::get::<HoldoutReport>("/api/holdout").await {
            Ok(report) => set_holdout.set(Some(report)),
            Err(err) => set_holdout_error.set(err),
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
                        let daily = stats.daily;
                        // The last two weeks, positively framed: how many of
                        // these days saw any training, never a broken streak.
                        let recent: Vec<api::Day> = daily
                            .iter()
                            .rev()
                            .take(14)
                            .rev()
                            .cloned()
                            .collect();
                        let active_days = recent.iter().filter(|day| day.reviews > 0).count();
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
                        let cells = recent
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
                                    <span class="number">{active_days.to_string()}</span>
                                    <span class="label">"of the last 14 days"</span>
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

                            {holdout.get().map(holdout_section)}
                            {
                                let message = holdout_error.get();
                                (!message.is_empty())
                                    .then(|| view! { <p class="error">{message}</p> })
                            }

                            <h2>"Reviews per day"</h2>
                            <div class="bars">{bars}</div>

                            <h2>"Recent activity"</h2>
                            <p class="hint">
                                {format!(
                                    "{active_days} of the last 14 days had activity.",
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
