use crate::cli::Format;
use crate::config::ScanConfig;
use crate::diagnostics::Diagnostic;
use crate::error::SkeltaError;
use crate::lang::{LanguageSpec, detect_language, matches_lang_filter};
use crate::model::TreeEntry;
use ignore::{WalkBuilder, WalkState, overrides::OverrideBuilder};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// A candidate file discovered during parallel directory traversal.
#[derive(Debug, Clone)]
pub struct DiscoveredFile {
    pub abs_path: PathBuf,
    pub rel_path: String,
    pub display_path: String,
    pub is_focused: bool,
    pub lang: &'static LanguageSpec,
}

/// Result of the parallel discovery phase.
pub struct DiscoveryResult {
    pub root_canon: PathBuf,
    pub root_name: String,
    pub scan_dir_display: String,
    pub focus_rel_display: Option<String>,
    pub files: Vec<DiscoveredFile>,
    pub tree_entries: Vec<TreeEntry>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Normalize a path relative to `root_canon` using `/` separators across all OSes.
pub fn normalize_rel_path(path: &Path, root_canon: &Path) -> String {
    let rel = path.strip_prefix(root_canon).unwrap_or(path);
    let mut parts: Vec<String> = rel
        .components()
        .filter_map(|c| match c {
            std::path::Component::Normal(os) => Some(os.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if parts.is_empty()
        && let Some(name) = path.file_name()
    {
        parts.push(name.to_string_lossy().into_owned());
    }
    parts.join("/")
}

/// Discover candidate code files and tree entries using multi-threaded `ignore` walking.
pub fn discover(config: &ScanConfig) -> Result<DiscoveryResult, SkeltaError> {
    let root_canon = dunce::canonicalize(&config.root)
        .map_err(|_| SkeltaError::InvalidRoot(config.root.clone()))?;

    let root_meta = std::fs::metadata(&root_canon)
        .map_err(|_| SkeltaError::InvalidRoot(config.root.clone()))?;
    let walk_root = root_canon.clone();
    let base_for_rel = if root_meta.is_dir() {
        root_canon.clone()
    } else {
        root_canon
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf()
    };

    let focus_canon = match &config.focus {
        Some(focus_input) => {
            let joined = base_for_rel.join(focus_input);
            let candidate = if focus_input.is_absolute() || !joined.exists() {
                focus_input.clone()
            } else {
                joined
            };
            let canon = dunce::canonicalize(&candidate).map_err(|_| SkeltaError::InvalidFocus {
                focus: focus_input.clone(),
                reason: "path does not exist".to_string(),
            })?;
            if !canon.starts_with(&base_for_rel) {
                return Err(SkeltaError::InvalidFocus {
                    focus: focus_input.clone(),
                    reason: format!("must be inside scan root '{}'", base_for_rel.display()),
                });
            }
            Some(canon)
        }
        None => None,
    };

    let mut override_builder = OverrideBuilder::new(&walk_root);
    for inc in &config.include {
        override_builder
            .add(inc)
            .map_err(|e| SkeltaError::InvalidPattern {
                kind: "include",
                pattern: inc.clone(),
                source: e,
            })?;
    }
    for exc in &config.exclude {
        let negated = if exc.starts_with('!') {
            exc.clone()
        } else {
            format!("!{exc}")
        };
        override_builder
            .add(&negated)
            .map_err(|e| SkeltaError::InvalidPattern {
                kind: "exclude",
                pattern: exc.clone(),
                source: e,
            })?;
    }
    let overrides = override_builder
        .build()
        .map_err(|e| SkeltaError::InvalidPattern {
            kind: "override",
            pattern: config
                .exclude
                .iter()
                .chain(config.include.iter())
                .cloned()
                .collect::<Vec<_>>()
                .join(", "),
            source: e,
        })?;

    let depth_outside = config.depth_outside;
    let focus_filter = focus_canon.clone();

    let mut builder = WalkBuilder::new(&walk_root);
    builder
        .overrides(overrides)
        .require_git(false)
        .hidden(!config.hidden)
        .git_ignore(!config.no_ignore)
        .ignore(!config.no_ignore)
        .parents(!config.no_ignore)
        .add_custom_ignore_filename(".skeltaignore")
        .follow_links(false);

    if config.jobs > 0 {
        builder.threads(config.jobs);
    }

    builder.filter_entry(move |entry| {
        let Some(focus) = &focus_filter else {
            return true;
        };
        let path = entry.path();
        if path.starts_with(focus) || focus.starts_with(path) {
            return true;
        }
        entry.depth() <= depth_outside
    });

    let files_acc: Mutex<Vec<DiscoveredFile>> = Mutex::new(Vec::new());
    let tree_acc: Mutex<Vec<TreeEntry>> = Mutex::new(Vec::new());
    let diag_acc: Mutex<Vec<Diagnostic>> = Mutex::new(Vec::new());

    let is_tree_only = config.format == Format::TreeOnly;
    let abs_paths = config.absolute_paths;
    let lang_filters = config.languages.clone();

    builder.build_parallel().run(|| {
        let files_acc = &files_acc;
        let tree_acc = &tree_acc;
        let diag_acc = &diag_acc;
        let base_for_rel = &base_for_rel;
        let focus_canon = &focus_canon;
        let lang_filters = &lang_filters;

        Box::new(move |result| {
            let entry = match result {
                Ok(e) => e,
                Err(err) => {
                    if let Ok(mut d) = diag_acc.lock() {
                        d.push(Diagnostic::warning(None, format!("traversal error: {err}")));
                    }
                    return WalkState::Continue;
                }
            };

            let path = entry.path();
            if entry.depth() == 0 && entry.file_type().is_some_and(|ft| ft.is_dir()) {
                return WalkState::Continue;
            }

            let is_dir = entry.file_type().is_some_and(|ft| ft.is_dir());
            let is_file = entry.file_type().is_some_and(|ft| ft.is_file());

            if is_tree_only && (is_dir || is_file) {
                let rel = normalize_rel_path(path, base_for_rel);
                if !rel.is_empty()
                    && let Ok(mut t) = tree_acc.lock()
                {
                    t.push(TreeEntry { path: rel, is_dir });
                }
                return WalkState::Continue;
            }

            if !is_file {
                return WalkState::Continue;
            }

            let Some(lang) = detect_language(path) else {
                return WalkState::Continue;
            };
            if !matches_lang_filter(lang, lang_filters) {
                return WalkState::Continue;
            }

            let rel_path = normalize_rel_path(path, base_for_rel);
            let display_path = if abs_paths {
                path.to_string_lossy().replace('\\', "/")
            } else {
                rel_path.clone()
            };

            let is_focused = match focus_canon {
                Some(focus) => path.starts_with(focus),
                None => true,
            };

            if let Ok(mut f) = files_acc.lock() {
                f.push(DiscoveredFile {
                    abs_path: path.to_path_buf(),
                    rel_path,
                    display_path,
                    is_focused,
                    lang,
                });
            }

            WalkState::Continue
        })
    });

    let mut files = files_acc.into_inner().unwrap_or_default();
    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));

    let mut tree_entries = tree_acc.into_inner().unwrap_or_default();
    tree_entries.sort();

    let diagnostics = diag_acc.into_inner().unwrap_or_default();

    let root_name = root_canon
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| ".".to_string());

    let scan_dir_display = if config.absolute_paths {
        root_canon.to_string_lossy().replace('\\', "/")
    } else {
        root_name.clone()
    };

    let focus_rel_display = focus_canon.as_ref().map(|f| {
        if config.absolute_paths {
            f.to_string_lossy().replace('\\', "/")
        } else {
            normalize_rel_path(f, &base_for_rel)
        }
    });

    Ok(DiscoveryResult {
        root_canon,
        root_name,
        scan_dir_display,
        focus_rel_display,
        files,
        tree_entries,
        diagnostics,
    })
}

/// Check if raw bytes look like binary or minified/generated code.
pub fn detect_unsuitable_content(rel_path: &str, bytes: &[u8]) -> Option<&'static str> {
    let sample_len = bytes.len().min(8192);
    let sample = &bytes[..sample_len];

    if sample.contains(&0) {
        return Some("binary file (NUL byte detected)");
    }

    let lower = rel_path.to_ascii_lowercase();
    if lower.ends_with(".min.js") || lower.ends_with(".min.css") || lower.ends_with(".bundle.js") {
        return Some("minified bundle skipped");
    }

    if sample_len >= 512 {
        let newlines = sample.iter().filter(|&&b| b == b'\n').count();
        let avg_line = sample_len / (newlines + 1);
        if avg_line > 500 {
            return Some("minified or single-line generated file skipped");
        }
    }

    None
}
