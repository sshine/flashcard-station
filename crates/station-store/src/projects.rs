//! Project CRUD, per owner. Every query here filters on the owner, so a
//! project id from another account looks like an id that does not exist.

use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{StoreError, model::Project};
use sqlx::PgPool;

/// The project a fresh account is seeded with.
pub const DEFAULT_PROJECT_NAME: &str = "Main";

/// Creates a project, refusing a duplicate name for the same owner.
///
/// Two owners may each have a "Main"; one owner may not have two.
pub async fn create_project(
    pool: &PgPool,
    owner_id: Uuid,
    name: &str,
) -> Result<Project, StoreError> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM projects WHERE owner_id = $1 AND name = $2)
           AS "exists!""#,
        owner_id,
        name
    )
    .fetch_one(pool)
    .await?;
    if exists {
        return Err(StoreError::NameTaken(name.to_owned()));
    }
    let project = sqlx::query_as!(
        Project,
        "INSERT INTO projects (owner_id, name) VALUES ($1, $2)
         RETURNING id, owner_id, name, created_at",
        owner_id,
        name
    )
    .fetch_one(pool)
    .await?;
    Ok(project)
}

/// Lists one owner's projects by recency: the one most recently fed a dump
/// first, and a project never fed by when it was made.
///
/// The project picker fills the screen with these, and the agent page lists
/// them the same way, so both say "what you worked on last".
pub async fn list_projects(pool: &PgPool, owner_id: Uuid) -> Result<Vec<Project>, StoreError> {
    let projects = sqlx::query_as!(
        Project,
        r#"SELECT p.id, p.owner_id, p.name, p.created_at
           FROM projects p
           LEFT JOIN dumps d ON d.project_id = p.id
           WHERE p.owner_id = $1
           GROUP BY p.id
           ORDER BY MAX(d.created_at) DESC NULLS LAST, p.created_at ASC"#,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(projects)
}

/// A project as the picker lists it: the row, and how many words it actively
/// holds. The count is the project's own membership, so an unloaded load is
/// not in it.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ProjectSummary {
    pub id: Uuid,
    pub owner_id: Uuid,
    pub name: String,
    pub created_at: DateTime<Utc>,
    pub words: i64,
}

/// One owner's projects, each with its active word count, in the same order
/// [`list_projects`] uses: most recently fed first.
pub async fn list_project_summaries(
    pool: &PgPool,
    owner_id: Uuid,
) -> Result<Vec<ProjectSummary>, StoreError> {
    let projects = sqlx::query_as!(
        ProjectSummary,
        r#"SELECT p.id, p.owner_id, p.name, p.created_at,
                  (SELECT COUNT(*) FROM project_words pw
                   WHERE pw.project_id = p.id AND pw.retired_at IS NULL) AS "words!"
           FROM projects p
           LEFT JOIN dumps d ON d.project_id = p.id
           WHERE p.owner_id = $1
           GROUP BY p.id
           ORDER BY MAX(d.created_at) DESC NULLS LAST, p.created_at ASC"#,
        owner_id
    )
    .fetch_all(pool)
    .await?;
    Ok(projects)
}

/// One owner's project by id, for a page addressed by it. Another owner's id
/// is `None`, which the caller answers as `NotFound`.
pub async fn project_by_id(
    pool: &PgPool,
    owner_id: Uuid,
    id: Uuid,
) -> Result<Option<Project>, StoreError> {
    let project = sqlx::query_as!(
        Project,
        "SELECT id, owner_id, name, created_at FROM projects WHERE id = $1 AND owner_id = $2",
        id,
        owner_id
    )
    .fetch_optional(pool)
    .await?;
    Ok(project)
}

/// The owner's project a URL names, when there is one. The agent pages
/// address projects by name: a name is what a language model reads aloud.
pub async fn project_by_name(
    pool: &PgPool,
    owner_id: Uuid,
    name: &str,
) -> Result<Option<Project>, StoreError> {
    let project = sqlx::query_as!(
        Project,
        "SELECT id, owner_id, name, created_at FROM projects
         WHERE owner_id = $1 AND name = $2",
        owner_id,
        name
    )
    .fetch_optional(pool)
    .await?;
    Ok(project)
}

/// Renames one owner's project.
pub async fn rename_project(
    pool: &PgPool,
    owner_id: Uuid,
    id: Uuid,
    name: &str,
) -> Result<Project, StoreError> {
    let project = sqlx::query_as!(
        Project,
        "UPDATE projects SET name = $3 WHERE id = $1 AND owner_id = $2
         RETURNING id, owner_id, name, created_at",
        id,
        owner_id,
        name
    )
    .fetch_optional(pool)
    .await?
    .ok_or(StoreError::NoProjectById(id))?;
    Ok(project)
}

/// Deletes one owner's project and everything under it. The dump cascade does
/// the rest.
pub async fn delete_project(pool: &PgPool, owner_id: Uuid, id: Uuid) -> Result<(), StoreError> {
    let deleted = sqlx::query!(
        "DELETE FROM projects WHERE id = $1 AND owner_id = $2",
        id,
        owner_id
    )
    .execute(pool)
    .await?
    .rows_affected();
    if deleted == 0 {
        return Err(StoreError::NoProjectById(id));
    }
    Ok(())
}

/// Refuses an id that is not this owner's project, in the shape a missing
/// project takes: callers answer it as `NotFound`, never `Forbidden`, so an
/// id cannot be probed for existence.
pub async fn ensure_project(
    pool: &PgPool,
    owner_id: Uuid,
    project_id: Uuid,
) -> Result<(), StoreError> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM projects WHERE id = $1 AND owner_id = $2)
           AS "exists!""#,
        project_id,
        owner_id
    )
    .fetch_one(pool)
    .await?;
    if exists {
        Ok(())
    } else {
        Err(StoreError::NoProjectById(project_id))
    }
}
