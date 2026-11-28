use serde::{Deserialize, Serialize};

/// Severity of a non-fatal diagnostic produced during discovery, caching, or parsing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagnosticSeverity {
    Info,
    Warning,
    Error,
}

/// Non-fatal diagnostic emitted while scanning a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Diagnostic {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub severity: DiagnosticSeverity,
    pub message: String,
}

impl Diagnostic {
    pub fn info(path: Option<String>, message: impl Into<String>) -> Self {
        Self {
            path,
            severity: DiagnosticSeverity::Info,
            message: message.into(),
        }
    }

    pub fn warning(path: Option<String>, message: impl Into<String>) -> Self {
        Self {
            path,
            severity: DiagnosticSeverity::Warning,
            message: message.into(),
        }
    }

    pub fn error(path: Option<String>, message: impl Into<String>) -> Self {
        Self {
            path,
            severity: DiagnosticSeverity::Error,
            message: message.into(),
        }
    }
}
