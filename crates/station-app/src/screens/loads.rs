//! Loads: every paste that became words — across all projects, or one
//! project's own.

use leptos::prelude::*;

use crate::api::{self, Job, JobEntry, Project};
use crate::app::Screen;
use crate::screens::Header;

/// One row of the loads list, whichever source it came from.
#[derive(Clone)]
struct Row {
    when: String,
    project: String,
    what: String,
    dump_id: Option<String>,
}

/// A job row as the list shows it.
fn row(job: Job, project: String) -> Row {
    let when = job
        .created_at
        .get(0..16)
        .unwrap_or(&job.created_at)
        .replace('T', " ");
    let what = match job.status.as_str() {
        "done" => job.note.clone().unwrap_or_else(|| "done".to_owned()),
        "failed" => job.error.clone().unwrap_or_else(|| "failed".to_owned()),
        "cancelled" => "cancelled".to_owned(),
        other => format!("{other}…"),
    };
    Row {
        when,
        project,
        what,
        dump_id: job.dump_id,
    }
}

#[component]
pub fn Loads(project: Option<Project>, set_screen: WriteSignal<Screen>) -> impl IntoView {
    let (rows, set_rows) = signal(Vec::<Row>::new());
    let (error, set_error) = signal(String::new());

    let fetch_project = project.clone();
    leptos::task::spawn_local(async move {
        match fetch_project {
            Some(project) => {
                let path = format!("/api/projects/{}/jobs", project.id);
                match api::get::<Vec<Job>>(&path).await {
                    Ok(jobs) => set_rows.set(
                        jobs.into_iter()
                            .map(|job| row(job, project.name.clone()))
                            .collect(),
                    ),
                    Err(err) => set_error.set(err),
                }
            }
            None => match api::get::<Vec<JobEntry>>("/api/jobs").await {
                Ok(entries) => set_rows.set(
                    entries
                        .into_iter()
                        .map(|entry| row(entry.job, entry.project_name))
                        .collect(),
                ),
                Err(err) => set_error.set(err),
            },
        }
    });

    let heading = match &project {
        Some(project) => format!("Loads in {}", project.name),
        None => "Every project".to_owned(),
    };
    let filtered = project.is_some();

    view! {
        <div class="screen">
            <Header title="Loads" set_screen />
            <h2>{heading}</h2>
            {move || {
                let message = error.get();
                (!message.is_empty()).then(|| view! { <p class="error">{message}</p> })
            }}
            <ul class="loads">
                {move || {
                    rows.get()
                        .into_iter()
                        .map(|row| {
                            let dump_id = row.dump_id.clone();
                            let open = dump_id.clone();
                            view! {
                                <li>
                                    <button
                                        class="load-row"
                                        disabled=dump_id.is_none()
                                        on:click=move |_| {
                                            if let Some(id) = open.clone() {
                                                set_screen.set(Screen::Load(id));
                                            }
                                        }
                                    >
                                        <span class="when">{row.when}</span>
                                        <span class="project">{row.project}</span>
                                        <span class="what">{row.what}</span>
                                    </button>
                                </li>
                            }
                        })
                        .collect::<Vec<_>>()
                }}
            </ul>
            {filtered
                .then(|| {
                    view! {
                        <div class="row">
                            <button on:click=move |_| set_screen.set(Screen::Loads(None))>
                                "All projects"
                            </button>
                        </div>
                    }
                })}
        </div>
    }
}
