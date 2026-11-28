use std::path::PathBuf;
use thiserror::Error;

/// Errors returned by Skelta library operations.
#[derive(Debug, Error)]
pub enum SkeltaError {
    #[error("scan path '{0}' does not exist or is not accessible")]
    InvalidRoot(PathBuf),

    #[error("invalid --focus path '{focus}': {reason}")]
    InvalidFocus { focus: PathBuf, reason: String },

    #[error("invalid {kind} pattern '{pattern}': {source}")]
    InvalidPattern {
        kind: &'static str,
        pattern: String,
        #[source]
        source: ignore::Error,
    },

    #[error("invalid configuration: {0}")]
    InvalidConfig(String),

    #[error("cache error at '{path}': {message}")]
    Cache { path: PathBuf, message: String },

    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serialization error: {0}")]
    Serde(#[from] serde_json::Error),

    #[error("strict mode failed due to {0} file/traversal error(s)")]
    StrictFailures(usize),
}
