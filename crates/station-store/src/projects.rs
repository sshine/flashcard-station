//! Project CRUD, minus the U — the default project can never be renamed away,
//! so renaming is a query the screens call and nothing here guards.

use uuid::Uuid;

use crate::{StoreError, model::Project};
use sqlx::PgPool;

/// The project a fresh database is seeded with.
pub const DEFAULT_PROJECT_NAME: &str = "Main";

/// Creates a project, refusing a duplicate name.
pub async fn create_project(pool: &PgPool, name: &str) -> Result<Project, StoreError> {
    let exists = sqlx::query_scalar!(
        r#"SELECT EXISTS (SELECT 1 FROM projects WHERE name = $1) AS "exists!""#,
        name
    )
    .fetch_one(pool)
    .await?;
    if exists {
        return Err(StoreError::NameTaken(name.to_owned()));
    }
    let project = sqlx::query_as!(
        Project,
        "INSERT INTO projects (name) VALUES ($1) RETURNING id, name, created_at",
        name
    )
    .fetch_one(pool)
    .await?;
    Ok(project)
}

/// Lists projects by recency: the one most recently fed a dump first, and a
/// project never fed by when it was made.
///
/// The project picker fills the screen with these, and the agent page lists
/// them the same way, so both say "what you worked on last".
pub async fn list_projects(pool: &PgPool) -> Result<Vec<Project>, StoreError> {
    let projects = sqlx::query_as!(
        Project,
        r#"SELECT p.id, p.name, p.created_at
           FROM projects p
           LEFT JOIN dumps d ON d.project_id = p.id
           GROUP BY p.id
           ORDER BY MAX(d.created_at) DESC NULLS LAST, p.created_at ASC"#
    )
    .fetch_all(pool)
    .await?;
    Ok(projects)
}

/// One project by id, for a page addressed by it.
pub async fn project_by_id(pool: &PgPool, id: Uuid) -> Result<Option<Project>, StoreError> {
    let project = sqlx::query_as!(
        Project,
        "SELECT id, name, created_at FROM projects WHERE id = $1",
        id
    )
    .fetch_optional(pool)
    .await?;
    Ok(project)
}

/// The project a URL names, when there is one. The agent pages address
/// projects by name: a name is what a language model reads aloud.
pub async fn project_by_name(pool: &PgPool, name: &str) -> Result<Option<Project>, StoreError> {
    let project = sqlx::query_as!(
        Project,
        "SELECT id, name, created_at FROM projects WHERE name = $1",
        name
    )
    .fetch_optional(pool)
    .await?;
    Ok(project)
}

/// Renames a project.
pub async fn rename_project(pool: &PgPool, id: Uuid, name: &str) -> Result<Project, StoreError> {
    let project = sqlx::query_as!(
        Project,
        "UPDATE projects SET name = $2 WHERE id = $1 RETURNING id, name, created_at",
        id,
        name
    )
    .fetch_optional(pool)
    .await?
    .ok_or_else(|| StoreError::NoProject(name.to_owned()))?;
    Ok(project)
}

/// Deletes a project and everything under it. The dump cascade does the rest.
pub async fn delete_project(pool: &PgPool, id: Uuid) -> Result<(), StoreError> {
    sqlx::query!("DELETE FROM projects WHERE id = $1", id)
        .execute(pool)
        .await?;
    Ok(())
}
