//! The two failure shapes: what stops a startup, and what an API call answers
//! with.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum StartupError {
    #[error("reading {path}: {source}")]
    DatabaseUrlFile {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("no database URL: give --database-url or STATION_DATABASE_URL_FILE")]
    NoDatabase,

    #[error("the database: {0}")]
    Database(#[from] station_store::StoreError),

    #[error("{0}")]
    Retention(#[from] station_srs::InvalidRetention),

    #[error("the new-word order {0:?} is not fsrs6 or components")]
    SrsAlgorithm(String),

    #[error("the LLM gateway's environment (OPENCODE_API_KEY): {0}")]
    Llm(#[from] station_pipeline::PipelineError),

    #[error("reading the OIDC provider's discovery document: {0}")]
    Discovery(#[from] reqwest::Error),

    #[error("the OIDC provider's discovery document names no {0} endpoint")]
    NoEndpoint(&'static str),

    #[error("reading the session key {path}: {source}")]
    SessionKeyFile {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("the session key in {path} is {len} bytes; 32 is what a cookie is signed with")]
    SessionKeyWrongSize { path: PathBuf, len: usize },

    #[error("reading the OIDC client secret {path}: {source}")]
    ClientSecretFile {
        path: PathBuf,
        source: std::io::Error,
    },

    #[error("binding or serving: {0}")]
    Io(#[from] std::io::Error),
}

/// What an API route answers a failure with: one JSON object, the shape the
/// frontend reads.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct ApiError {
    pub status: axum::http::StatusCode,
    pub message: String,
}

impl ApiError {
    /// A not-found with the message the frontend shows.
    pub fn not_found(message: impl Into<String>) -> Self {
        ApiError {
            status: axum::http::StatusCode::NOT_FOUND,
            message: message.into(),
        }
    }

    /// A bad request with the message the frontend shows.
    pub fn bad_request(message: impl Into<String>) -> Self {
        ApiError {
            status: axum::http::StatusCode::BAD_REQUEST,
            message: message.into(),
        }
    }

    /// Whatever the database said, as a 500.
    pub fn internal(source: impl std::error::Error) -> Self {
        ApiError {
            status: axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            message: source.to_string(),
        }
    }
}

impl From<station_store::StoreError> for ApiError {
    fn from(source: station_store::StoreError) -> Self {
        match source {
            station_store::StoreError::NoProject(_)
            | station_store::StoreError::NoProjectById(_)
            | station_store::StoreError::NoCard(_)
            | station_store::StoreError::NoWord(_)
            | station_store::StoreError::NoJob(_)
            | station_store::StoreError::NotInHoldout(_)
            | station_store::StoreError::NoDueProbe(_)
            | station_store::StoreError::NoDump(_) => ApiError::not_found(source.to_string()),
            station_store::StoreError::NameTaken(_) => ApiError::bad_request(source.to_string()),
            _ => ApiError::internal(source),
        }
    }
}

impl axum::response::IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        (
            self.status,
            axum::Json(serde_json::json!({ "error": self.message })),
        )
            .into_response()
    }
}
