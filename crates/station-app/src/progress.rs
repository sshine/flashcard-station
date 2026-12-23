//! The wait timeline shared by the paste and exercise screens: one step per
//! phase, each finished step carrying its wall time, the running step carrying
//! a spinner and a live timer, and an optional report line underneath.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use leptos::prelude::*;

/// One line of a progress timeline: the step's label, an optional count or
/// detail, the elapsed `.took` time, and whether it is the active step.
#[derive(Clone, Debug, PartialEq)]
pub struct ProgressStep {
    pub text: String,
    pub detail: Option<String>,
    pub took: String,
    pub active: bool,
}

impl ProgressStep {
    /// A finished step with its wall time.
    pub fn done(text: impl Into<String>, took: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            detail: None,
            took: took.into(),
            active: false,
        }
    }

    /// The step currently running, without extra detail.
    pub fn active(text: impl Into<String>, took: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            detail: None,
            took: took.into(),
            active: true,
        }
    }

    /// The step currently running, with a count or detail beside its label.
    pub fn active_detail(
        text: impl Into<String>,
        detail: impl Into<String>,
        took: impl Into<String>,
    ) -> Self {
        Self {
            text: text.into(),
            detail: Some(detail.into()),
            took: took.into(),
            active: true,
        }
    }
}

impl ProgressStep {
    fn line(&self) -> String {
        match &self.detail {
            Some(detail) => format!("{} {}", self.text, detail),
            None => self.text.clone(),
        }
    }
}

/// The shared wait timeline: `.log` list, `.active` spinner, `.took`
/// durations, and an optional `.report` line.
#[component]
pub fn ProgressTimeline(steps: Vec<ProgressStep>, total: Option<String>) -> impl IntoView {
    view! {
        <ol class="log">
            {steps
                .into_iter()
                .map(|step| {
                    let text = step.line();
                    if step.active {
                        view! {
                            <li class="active">
                                <span class="step">
                                    <span class="spinner"></span>
                                    <span class="label">{text}</span>
                                    <span class="took">{step.took}</span>
                                </span>
                            </li>
                        }
                            .into_any()
                    } else {
                        view! {
                            <li class="phase">
                                <span class="step">
                                    <span class="label">{text}</span>
                                    <span class="took">{step.took}</span>
                                </span>
                            </li>
                        }
                            .into_any()
                    }
                })
                .collect::<Vec<_>>()}
        </ol>
        {total.map(|total| view! { <p class="report">{total}</p> })}
    }
}

/// A timestamp string as browser milliseconds; an invalid stamp parses to
/// nothing.
pub fn parse_timestamp(text: &str) -> Option<f64> {
    let parsed = js_sys::Date::parse(text);
    (!parsed.is_nan()).then_some(parsed)
}

/// A timestamp from a job or set row as browser milliseconds; absent or
/// invalid stamps parse to nothing.
pub fn parse_ms(stamp: &Option<String>) -> Option<f64> {
    stamp.as_deref().and_then(parse_timestamp)
}

/// A duration the way a person reads it: sub-second tenths, whole seconds,
/// then minutes and hours.
pub fn fmt_ms(ms: f64) -> String {
    let seconds = (ms / 1000.0).max(0.0);
    if seconds < 1.0 {
        format!("{seconds:.1}s")
    } else if seconds < 60.0 {
        format!("{seconds:.0}s")
    } else if seconds < 3600.0 {
        let minutes = (seconds / 60.0).floor();
        format!("{minutes:.0}m {:.0}s", seconds - minutes * 60.0)
    } else {
        let hours = (seconds / 3600.0).floor();
        let minutes = ((seconds - hours * 3600.0) / 60.0).floor();
        format!("{hours:.0}h {minutes:.0}m")
    }
}

/// The browser's wall clock, ticking once a second while the component lives,
/// for a running step's live timer.
pub fn use_now_ms() -> ReadSignal<f64> {
    let (now_ms, set_now_ms) = signal(js_sys::Date::now());
    let alive = Arc::new(AtomicBool::new(true));
    let alive_for_cleanup = alive.clone();
    on_cleanup(move || {
        alive_for_cleanup.store(false, Ordering::Relaxed);
    });
    leptos::task::spawn_local(async move {
        loop {
            crate::timer::sleep_ms(1_000).await;
            if !alive.load(Ordering::Relaxed) {
                break;
            }
            set_now_ms.set(js_sys::Date::now());
        }
    });
    now_ms
}
