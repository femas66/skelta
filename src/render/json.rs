use crate::diagnostics::Diagnostic;
use crate::model::{Blueprint, BlueprintStats, DependencyEdge, FileBlueprint};
use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{self, Write};

pub const JSON_SCHEMA_VERSION: u32 = 2;

#[derive(Serialize)]
struct JsonMetadata<'a> {
    scan_directory: &'a str,
    focused_path: Option<&'a str>,
    total_files: usize,
    total_focused_files: usize,
}

#[derive(Serialize)]
struct AgentJsonOutput<'a> {
    schema_version: u32,
    skelta_version: &'static str,
    project_metadata: JsonMetadata<'a>,
    files: &'a BTreeMap<String, FileBlueprint>,
    #[serde(skip_serializing_if = "slice_is_empty")]
    local_dependency_graph: &'a [DependencyEdge],
    #[serde(skip_serializing_if = "slice_is_empty")]
    diagnostics: &'a [Diagnostic],
    stats: &'a BlueprintStats,
}

fn slice_is_empty<T>(s: &&[T]) -> bool {
    s.is_empty()
}

/// Render the blueprint as structured pretty JSON (`agent-json` v2).
pub fn render<W: Write>(bp: &Blueprint, writer: &mut W) -> io::Result<()> {
    let payload = AgentJsonOutput {
        schema_version: JSON_SCHEMA_VERSION,
        skelta_version: env!("CARGO_PKG_VERSION"),
        project_metadata: JsonMetadata {
            scan_directory: &bp.scan_directory,
            focused_path: bp.focused_path.as_deref(),
            total_files: bp.stats.total_files,
            total_focused_files: bp.stats.focused_files,
        },
        files: &bp.files,
        local_dependency_graph: &bp.dependency_graph,
        diagnostics: &bp.diagnostics,
        stats: &bp.stats,
    };

    serde_json::to_writer_pretty(&mut *writer, &payload)
        .map_err(|e| io::Error::other(format!("failed to serialize json: {e}")))?;
    writeln!(writer)
}
