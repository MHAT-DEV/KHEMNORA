//! Typed errors for update supervision.

use std::path::PathBuf;

#[derive(Debug, thiserror::Error)]
pub enum SupervisorError {
    #[error("recovery state is invalid: {0}")]
    State(String),
    #[error("another update or rollback is already in progress")]
    Busy,
    #[error("path is outside the allowed recovery area: {0}")]
    Path(String),
    #[error("update snapshot is invalid: {0}")]
    Snapshot(String),
    #[error("rollback could not complete: {0}")]
    Rollback(String),
    #[error("I/O error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("not supported on this platform: {0}")]
    Unsupported(&'static str),
}

pub type Result<T> = std::result::Result<T, SupervisorError>;

pub fn io_error(path: impl Into<PathBuf>, source: std::io::Error) -> SupervisorError {
    SupervisorError::Io {
        path: path.into(),
        source,
    }
}
