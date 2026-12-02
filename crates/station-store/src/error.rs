//! What the queries fail with, in one shape.

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("the database: {0}")]
    Database(#[from] sqlx::Error),

    #[error("a migration failed to apply: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),

    #[error("no project named {0}")]
    NoProject(String),

    #[error("a project called {0} already exists")]
    NameTaken(String),

    #[error("no card for word {0}")]
    NoCard(uuid::Uuid),
}
