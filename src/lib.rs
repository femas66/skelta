pub mod cache;
pub mod cli;
pub mod config;
pub mod diagnostics;
pub mod discover;
pub mod error;
pub mod extract;
pub mod graph;
pub mod lang;
pub mod model;
pub mod render;

use crate::cache::{
    CacheEntry, CacheFile, load_cache, resolve_cache_path, save_cache_atomic, sha256_hex,
};
use crate::cli::Format;
use crate::config::ScanConfig;
use crate::diagnostics::{Diagnostic, DiagnosticSeverity};
use crate::discover::{detect_unsuitable_content, discover};
use crate::error::SkeltaError;
use crate::extract::extract_file;
use crate::graph::build_dependency_graph;
use crate::model::{Blueprint, BlueprintStats, FileBlueprint, Symbol, Visibility};
use rayon::prelude::*;
use std::collections::{BTreeMap, HashSet};
use std::time::{Instant, SystemTime};

struct ProcessedItem {
    rel_path: String,
    file: FileBlueprint,
    new_cache: Option<CacheEntry>,
    diagnostics: Vec<Diagnostic>,
    skipped: bool,
}

/// Scan a codebase according to `config` and produce a structural [`Blueprint`].
pub fn scan(config: &ScanConfig) -> Result<Blueprint, SkeltaError> {
    let started = Instant::now();
    let discovery = discover(config)?;

    if config.format == Format::TreeOnly {
        return Ok(Blueprint {
            root_name: discovery.root_name,
            scan_directory: discovery.scan_dir_display,
            focused_path: discovery.focus_rel_display,
            files: BTreeMap::new(),
            tree_entries: discovery.tree_entries,
            dependency_graph: Vec::new(),
            diagnostics: discovery.diagnostics,
            stats: BlueprintStats {
                elapsed_ms: started.elapsed().as_millis() as u64,
                ..BlueprintStats::default()
            },
        });
    }

    let mut all_diagnostics = discovery.diagnostics;

    let cache_path = if config.no_cache {
        None
    } else {
        Some(resolve_cache_path(
            &discovery.root_canon,
            config.cache_dir.as_deref(),
        )?)
    };

    let mut cache_file = match &cache_path {
        Some(path) => {
            let (loaded, diag) = load_cache(path, &discovery.root_canon);
            if let Some(d) = diag {
                all_diagnostics.push(d);
            }
            loaded
        }
        None => CacheFile::empty(&discovery.root_canon),
    };

    let with_docs = config.with_docs;
    let max_size = config.max_file_size;
    let cache_snapshot = &cache_file.entries;

    let process_all = || {
        discovery
            .files
            .par_iter()
            .map(|df| process_discovered(df, cache_snapshot, max_size, with_docs, config.no_cache))
            .collect::<Vec<_>>()
    };

    let processed = if config.jobs > 0 {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(config.jobs)
            .build()
            .map_err(|e| SkeltaError::InvalidConfig(format!("failed to build thread pool: {e}")))?;
        pool.install(process_all)
    } else {
        process_all()
    };

    let mut files_by_rel: BTreeMap<String, FileBlueprint> = BTreeMap::new();
    let mut seen_rel_paths: HashSet<String> = HashSet::new();
    let mut stats = BlueprintStats::default();

    for mut item in processed {
        all_diagnostics.extend(item.diagnostics);
        if item.skipped {
            stats.skipped_files += 1;
            continue;
        }

        seen_rel_paths.insert(item.rel_path.clone());
        if let Some(entry) = item.new_cache {
            cache_file.entries.insert(item.rel_path.clone(), entry);
        }

        if !config.with_docs {
            strip_docs(&mut item.file.symbols);
        }

        if config.public_only {
            item.file.symbols = filter_public_symbols(item.file.symbols);
        }

        stats.total_files += 1;
        if item.file.is_focused {
            stats.focused_files += 1;
            if item.file.cache_hit {
                stats.cache_hits += 1;
            } else {
                stats.cache_misses += 1;
            }
        } else {
            stats.out_of_focus_files += 1;
        }
        stats.raw_bytes += item.file.raw_bytes;
        stats.total_symbols += count_symbols(&item.file.symbols);
        stats.total_dependencies += item.file.dependencies.len();

        files_by_rel.insert(item.rel_path, item.file);
    }

    if let Some(path) = &cache_path {
        // Prune deleted files from cache only on unfiltered full scans.
        if config.focus.is_none()
            && config.include.is_empty()
            && config.exclude.is_empty()
            && config.languages.is_empty()
        {
            cache_file.entries.retain(|k, _| seen_rel_paths.contains(k));
        }
        if let Err(err) = save_cache_atomic(path, &cache_file) {
            all_diagnostics.push(Diagnostic::warning(
                None,
                format!("could not persist cache: {err}"),
            ));
        }
    }

    let raw_edges = build_dependency_graph(&files_by_rel, &discovery.root_canon);
    let (files, dependency_graph) = if config.absolute_paths {
        let edges = raw_edges
            .into_iter()
            .map(|e| crate::model::DependencyEdge {
                from: files_by_rel.get(&e.from).map_or(e.from, |f| f.path.clone()),
                to: files_by_rel.get(&e.to).map_or(e.to, |f| f.path.clone()),
            })
            .collect();
        let abs_files = files_by_rel
            .into_values()
            .map(|fb| (fb.path.clone(), fb))
            .collect();
        (abs_files, edges)
    } else {
        (files_by_rel, raw_edges)
    };

    stats.elapsed_ms = started.elapsed().as_millis() as u64;

    if config.strict {
        let err_count = all_diagnostics
            .iter()
            .filter(|d| d.severity == DiagnosticSeverity::Error)
            .count();
        if err_count > 0 {
            return Err(SkeltaError::StrictFailures(err_count));
        }
    }

    Ok(Blueprint {
        root_name: discovery.root_name,
        scan_directory: discovery.scan_dir_display,
        focused_path: discovery.focus_rel_display,
        files,
        tree_entries: discovery.tree_entries,
        dependency_graph,
        diagnostics: all_diagnostics,
        stats,
    })
}

fn process_discovered(
    df: &discover::DiscoveredFile,
    cache: &BTreeMap<String, CacheEntry>,
    max_file_size: u64,
    with_docs: bool,
    no_cache: bool,
) -> ProcessedItem {
    if !df.is_focused {
        return ProcessedItem {
            rel_path: df.rel_path.clone(),
            file: FileBlueprint {
                path: df.display_path.clone(),
                language: df.lang.name.to_string(),
                is_focused: false,
                symbols: Vec::new(),
                dependencies: Vec::new(),
                raw_bytes: 0,
                cache_hit: false,
            },
            new_cache: None,
            diagnostics: Vec::new(),
            skipped: false,
        };
    }

    let meta = match std::fs::metadata(&df.abs_path) {
        Ok(m) => m,
        Err(err) => {
            return ProcessedItem {
                rel_path: df.rel_path.clone(),
                file: FileBlueprint {
                    path: df.display_path.clone(),
                    language: df.lang.name.to_string(),
                    is_focused: true,
                    symbols: Vec::new(),
                    dependencies: Vec::new(),
                    raw_bytes: 0,
                    cache_hit: false,
                },
                new_cache: None,
                diagnostics: vec![Diagnostic::error(
                    Some(df.display_path.clone()),
                    format!("failed to read metadata: {err}"),
                )],
                skipped: true,
            };
        }
    };

    let file_size = meta.len();
    if file_size > max_file_size {
        return ProcessedItem {
            rel_path: df.rel_path.clone(),
            file: FileBlueprint {
                path: df.display_path.clone(),
                language: df.lang.name.to_string(),
                is_focused: true,
                symbols: Vec::new(),
                dependencies: Vec::new(),
                raw_bytes: file_size,
                cache_hit: false,
            },
            new_cache: None,
            diagnostics: vec![Diagnostic::warning(
                Some(df.display_path.clone()),
                format!(
                    "skipped file exceeding --max-file-size ({file_size} > {max_file_size} bytes)"
                ),
            )],
            skipped: true,
        };
    }

    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos())
        .unwrap_or(0);

    // Cache always stores symbols with docstrings populated (`CACHE_SCHEMA_VERSION = 3`).
    // Callers that do not request `--with-docs` strip docs in memory after cache retrieval.
    if !no_cache
        && let Some(entry) = cache.get(&df.rel_path)
        && entry.modified_ns == modified_ns
        && modified_ns > 0
        && entry.file_size == file_size
    {
        return ProcessedItem {
            rel_path: df.rel_path.clone(),
            file: FileBlueprint {
                path: df.display_path.clone(),
                language: df.lang.name.to_string(),
                is_focused: true,
                symbols: entry.symbols.clone(),
                dependencies: entry.dependencies.clone(),
                raw_bytes: file_size,
                cache_hit: true,
            },
            new_cache: None,
            diagnostics: Vec::new(),
            skipped: false,
        };
    }

    let bytes = match std::fs::read(&df.abs_path) {
        Ok(b) => b,
        Err(err) => {
            return ProcessedItem {
                rel_path: df.rel_path.clone(),
                file: FileBlueprint {
                    path: df.display_path.clone(),
                    language: df.lang.name.to_string(),
                    is_focused: true,
                    symbols: Vec::new(),
                    dependencies: Vec::new(),
                    raw_bytes: 0,
                    cache_hit: false,
                },
                new_cache: None,
                diagnostics: vec![Diagnostic::error(
                    Some(df.display_path.clone()),
                    format!("failed to read file: {err}"),
                )],
                skipped: true,
            };
        }
    };

    if let Some(reason) = detect_unsuitable_content(&df.rel_path, &bytes) {
        return ProcessedItem {
            rel_path: df.rel_path.clone(),
            file: FileBlueprint {
                path: df.display_path.clone(),
                language: df.lang.name.to_string(),
                is_focused: true,
                symbols: Vec::new(),
                dependencies: Vec::new(),
                raw_bytes: bytes.len() as u64,
                cache_hit: false,
            },
            new_cache: None,
            diagnostics: vec![Diagnostic::warning(Some(df.display_path.clone()), reason)],
            skipped: true,
        };
    }

    let hash = if no_cache {
        String::new()
    } else {
        sha256_hex(&bytes)
    };

    if !no_cache
        && !hash.is_empty()
        && let Some(entry) = cache.get(&df.rel_path)
        && entry.sha256 == hash
    {
        let mut refreshed = entry.clone();
        refreshed.modified_ns = modified_ns;
        refreshed.file_size = file_size;
        return ProcessedItem {
            rel_path: df.rel_path.clone(),
            file: FileBlueprint {
                path: df.display_path.clone(),
                language: df.lang.name.to_string(),
                is_focused: true,
                symbols: entry.symbols.clone(),
                dependencies: entry.dependencies.clone(),
                raw_bytes: bytes.len() as u64,
                cache_hit: true,
            },
            new_cache: Some(refreshed),
            diagnostics: Vec::new(),
            skipped: false,
        };
    }

    // Always extract docs when caching is active so the cache serves both default and --with-docs runs.
    let extracted = extract_file(&df.rel_path, df.lang.id, &bytes, !no_cache || with_docs);
    let new_cache = if !no_cache {
        Some(CacheEntry {
            sha256: hash,
            modified_ns,
            file_size,
            language: df.lang.name.to_string(),
            symbols: extracted.symbols.clone(),
            dependencies: extracted.dependencies.clone(),
        })
    } else {
        None
    };

    ProcessedItem {
        rel_path: df.rel_path.clone(),
        file: FileBlueprint {
            path: df.display_path.clone(),
            language: df.lang.name.to_string(),
            is_focused: true,
            symbols: extracted.symbols,
            dependencies: extracted.dependencies,
            raw_bytes: bytes.len() as u64,
            cache_hit: false,
        },
        new_cache,
        diagnostics: extracted.diagnostics,
        skipped: false,
    }
}

fn strip_docs(symbols: &mut [Symbol]) {
    for sym in symbols {
        sym.doc = None;
        strip_docs(&mut sym.children);
    }
}

fn filter_public_symbols(symbols: Vec<Symbol>) -> Vec<Symbol> {
    symbols
        .into_iter()
        .filter_map(|mut sym| {
            sym.children = filter_public_symbols(sym.children);
            if sym.visibility == Visibility::Public || !sym.children.is_empty() {
                Some(sym)
            } else {
                None
            }
        })
        .collect()
}

fn count_symbols(symbols: &[Symbol]) -> usize {
    symbols.iter().map(|s| 1 + count_symbols(&s.children)).sum()
}
