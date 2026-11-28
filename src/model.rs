use crate::diagnostics::Diagnostic;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Structural category of an extracted code symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SymbolKind {
    Function,
    Method,
    Struct,
    Enum,
    Trait,
    Impl,
    Interface,
    Type,
    Class,
    Const,
    Static,
    Mod,
    Macro,
    Variable,
    Other,
}

/// Visibility of an extracted symbol.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Visibility {
    Public,
    Crate,
    Private,
}

/// Extracted structural symbol with bodies stripped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Symbol {
    pub kind: SymbolKind,
    pub name: String,
    pub signature: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub doc: Option<String>,
    pub visibility: Visibility,
    pub line: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<Symbol>,
}

/// Blueprint data for a single discovered source file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileBlueprint {
    pub path: String,
    pub language: String,
    pub is_focused: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub symbols: Vec<Symbol>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dependencies: Vec<String>,
    #[serde(skip)]
    pub raw_bytes: u64,
    #[serde(skip)]
    pub cache_hit: bool,
}

/// Directed local import/module dependency between two scanned files.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct DependencyEdge {
    pub from: String,
    pub to: String,
}

/// Execution and token-reduction statistics for a scan.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct BlueprintStats {
    pub total_files: usize,
    pub focused_files: usize,
    pub out_of_focus_files: usize,
    pub total_symbols: usize,
    pub total_dependencies: usize,
    pub cache_hits: usize,
    pub cache_misses: usize,
    pub skipped_files: usize,
    pub raw_bytes: u64,
    pub elapsed_ms: u64,
}

/// Complete codebase blueprint returned by `skelta::scan`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Blueprint {
    pub root_name: String,
    pub scan_directory: String,
    pub focused_path: Option<String>,
    pub files: BTreeMap<String, FileBlueprint>,
    #[serde(default)]
    pub tree_entries: Vec<TreeEntry>,
    #[serde(default)]
    pub dependency_graph: Vec<DependencyEdge>,
    #[serde(default)]
    pub diagnostics: Vec<Diagnostic>,
    pub stats: BlueprintStats,
}

/// Entry used to render a deterministic directory tree.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    pub is_dir: bool,
}
