//! What the queries fail with, in one shape.

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),

    #[error("a migration failed to apply: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),

    #[error("could not serialize an exercise sentence: {0}")]
    Json(#[from] serde_json::Error),

    #[error("no project named {0}")]
    NoProject(String),

    #[error("no project {0}")]
    NoProjectById(uuid::Uuid),

    #[error("a project called {0} already exists")]
    NameTaken(String),

    #[error("no word {0}")]
    NoWord(uuid::Uuid),

    #[error("no job {0}")]
    NoJob(uuid::Uuid),

    #[error("no load {0}")]
    NoDump(uuid::Uuid),

    #[error("no card for word {0}")]
    NoCard(uuid::Uuid),

    #[error("word {0} is not in this owner's holdout")]
    NotInHoldout(uuid::Uuid),

    #[error("word {0} has no probe due")]
    NoDueProbe(uuid::Uuid),
}
