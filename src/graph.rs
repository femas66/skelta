use crate::model::{DependencyEdge, FileBlueprint};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;

/// Build a deduplicated local dependency graph using language-aware import resolution
/// rather than naive identifier token matching.
pub fn build_dependency_graph(
    files: &BTreeMap<String, FileBlueprint>,
    root_canon: &Path,
) -> Vec<DependencyEdge> {
    let known_paths: BTreeSet<&str> = files.keys().map(String::as_str).collect();
    let go_module = read_go_module_name(root_canon);

    let mut dir_to_go_files: HashMap<String, Vec<String>> = HashMap::new();
    for (path, fb) in files {
        if fb.language == "go" && !path.ends_with("_test.go") {
            let dir = parent_dir(path);
            dir_to_go_files.entry(dir).or_default().push(path.clone());
        }
    }

    let mut edges: BTreeSet<DependencyEdge> = BTreeSet::new();

    for (src_path, fb) in files {
        for dep in &fb.dependencies {
            let targets = match fb.language.as_str() {
                "rust" => resolve_rust_dep(src_path, dep, &known_paths),
                "javascript" | "typescript" | "tsx" => resolve_js_dep(src_path, dep, &known_paths),
                "python" => resolve_python_dep(src_path, dep, &known_paths),
                "go" => resolve_go_dep(dep, go_module.as_deref(), &dir_to_go_files),
                _ => Vec::new(),
            };

            for target in targets {
                if target != *src_path {
                    edges.insert(DependencyEdge {
                        from: src_path.clone(),
                        to: target,
                    });
                }
            }
        }
    }

    edges.into_iter().collect()
}

fn parent_dir(rel_path: &str) -> String {
    match rel_path.rsplit_once('/') {
        Some((dir, _)) => dir.to_string(),
        None => String::new(),
    }
}

fn join_rel(dir: &str, child: &str) -> String {
    let mut parts: Vec<&str> = if dir.is_empty() {
        Vec::new()
    } else {
        dir.split('/').collect()
    };
    for seg in child.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn resolve_rust_dep(src_path: &str, dep: &str, known: &BTreeSet<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let trimmed = dep.trim().trim_end_matches(';').trim();
    let src_dir = parent_dir(src_path);

    if let Some(mod_name) = trimmed.strip_prefix("mod ") {
        let name = mod_name.trim();
        for cand in [
            join_rel(&src_dir, &format!("{name}.rs")),
            join_rel(&src_dir, &format!("{name}/mod.rs")),
        ] {
            if known.contains(cand.as_str()) {
                out.push(cand);
            }
        }
        return out;
    }

    let Some(use_body) = trimmed
        .strip_prefix("use ")
        .or_else(|| trimmed.strip_prefix("pub use "))
        .or_else(|| trimmed.strip_prefix("pub(crate) use "))
    else {
        return out;
    };

    let use_body = use_body.split(" as ").next().unwrap_or(use_body).trim();
    for expanded in expand_rust_use_group(use_body) {
        let expanded = expanded.split(" as ").next().unwrap_or(&expanded).trim();
        if let Some(rest) = expanded.strip_prefix("crate::") {
            let segs: Vec<&str> = rest
                .split("::")
                .take_while(|s| !s.starts_with('{') && *s != "*" && !s.is_empty())
                .collect();
            for len in (1..=segs.len()).rev() {
                let prefix = segs[..len].join("/");
                let mut matched = false;
                for cand in [
                    format!("src/{prefix}.rs"),
                    format!("src/{prefix}/mod.rs"),
                    format!("{prefix}.rs"),
                    format!("{prefix}/mod.rs"),
                ] {
                    if known.contains(cand.as_str()) {
                        out.push(cand);
                        matched = true;
                        break;
                    }
                }
                if matched {
                    break;
                }
            }
        } else if let Some(rest) = expanded.strip_prefix("super::") {
            let parent = parent_dir(&src_dir);
            let segs: Vec<&str> = rest
                .split("::")
                .take_while(|s| !s.starts_with('{') && *s != "*" && !s.is_empty())
                .collect();
            if let Some(first) = segs.first() {
                for cand in [
                    join_rel(&parent, &format!("{first}.rs")),
                    join_rel(&parent, &format!("{first}/mod.rs")),
                ] {
                    if known.contains(cand.as_str()) {
                        out.push(cand);
                        break;
                    }
                }
            }
        } else if let Some(rest) = expanded.strip_prefix("self::") {
            let segs: Vec<&str> = rest
                .split("::")
                .take_while(|s| !s.starts_with('{') && *s != "*" && !s.is_empty())
                .collect();
            if let Some(first) = segs.first() {
                for cand in [
                    join_rel(&src_dir, &format!("{first}.rs")),
                    join_rel(&src_dir, &format!("{first}/mod.rs")),
                ] {
                    if known.contains(cand.as_str()) {
                        out.push(cand);
                        break;
                    }
                }
            }
        }
    }

    out
}

fn expand_rust_use_group(use_body: &str) -> Vec<String> {
    if let (Some(open), Some(close)) = (use_body.find('{'), use_body.rfind('}'))
        && open < close
    {
        let prefix = use_body[..open].trim();
        let inner = &use_body[open + 1..close];
        return inner
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty() && *s != "self")
            .map(|item| format!("{prefix}{item}"))
            .collect();
    }
    vec![use_body.to_string()]
}

fn resolve_js_dep(src_path: &str, dep: &str, known: &BTreeSet<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let Some(spec) = extract_quoted_specifier(dep) else {
        return out;
    };
    if !spec.starts_with("./") && !spec.starts_with("../") {
        return out;
    }

    let src_dir = parent_dir(src_path);
    let base = join_rel(&src_dir, &spec);

    if known.contains(base.as_str()) {
        out.push(base);
        return out;
    }

    let exts = ["ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs"];
    for ext in exts {
        let cand = format!("{base}.{ext}");
        if known.contains(cand.as_str()) {
            out.push(cand);
            return out;
        }
    }
    for ext in exts {
        let cand = format!("{base}/index.{ext}");
        if known.contains(cand.as_str()) {
            out.push(cand);
            return out;
        }
    }
    out
}

fn resolve_python_dep(src_path: &str, dep: &str, known: &BTreeSet<&str>) -> Vec<String> {
    let mut out = Vec::new();
    let trimmed = dep.trim();
    let src_dir = parent_dir(src_path);

    if let Some(rest) = trimmed.strip_prefix("from ") {
        let module_part = rest.split_whitespace().next().unwrap_or("");
        let dots = module_part.bytes().take_while(|&b| b == b'.').count();
        let remainder = &module_part[dots..];

        let mut base_dir = src_dir;
        if dots > 1 {
            for _ in 0..(dots - 1) {
                base_dir = parent_dir(&base_dir);
            }
        }

        if dots > 0 {
            let sub = remainder.replace('.', "/");
            if !sub.is_empty() {
                for cand in [
                    join_rel(&base_dir, &format!("{sub}.py")),
                    join_rel(&base_dir, &format!("{sub}/__init__.py")),
                ] {
                    if known.contains(cand.as_str()) {
                        out.push(cand);
                    }
                }
            }
            return out;
        }

        let sub = remainder.replace('.', "/");
        for cand in [format!("{sub}.py"), format!("{sub}/__init__.py")] {
            if known.contains(cand.as_str()) {
                out.push(cand);
            }
        }
    } else if let Some(rest) = trimmed.strip_prefix("import ") {
        for item in rest.split(',') {
            let mod_name = item.trim().split(" as ").next().unwrap_or("").trim();
            if mod_name.is_empty() {
                continue;
            }
            let sub = mod_name.replace('.', "/");
            for cand in [format!("{sub}.py"), format!("{sub}/__init__.py")] {
                if known.contains(cand.as_str()) {
                    out.push(cand);
                }
            }
        }
    }

    out
}

fn resolve_go_dep(
    dep: &str,
    go_module: Option<&str>,
    dir_to_go_files: &HashMap<String, Vec<String>>,
) -> Vec<String> {
    let Some(module) = go_module else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for quoted in extract_all_quoted(dep) {
        if let Some(sub) = quoted.strip_prefix(module) {
            let rel_dir = sub.trim_start_matches('/');
            if let Some(files) = dir_to_go_files.get(rel_dir) {
                out.extend(files.iter().cloned());
            }
        }
    }
    out
}

fn read_go_module_name(root: &Path) -> Option<String> {
    let go_mod = root.join("go.mod");
    let meta = std::fs::symlink_metadata(&go_mod).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let text = std::fs::read_to_string(&go_mod).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("module ") {
            let name = rest.split_whitespace().next()?;
            return Some(name.to_string());
        }
    }
    None
}

fn extract_quoted_specifier(s: &str) -> Option<String> {
    extract_all_quoted(s).into_iter().next()
}

fn extract_all_quoted(s: &str) -> Vec<String> {
    let mut results = Vec::new();
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let q = bytes[i];
        if q == b'\'' || q == b'"' {
            let start = i + 1;
            i += 1;
            while i < bytes.len() && bytes[i] != q {
                if bytes[i] == b'\\' {
                    i += 1;
                }
                i += 1;
            }
            if i < bytes.len() {
                results.push(s[start..i].to_string());
            }
        }
        i += 1;
    }
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::FileBlueprint;

    fn file(path: &str, lang: &str, deps: &[&str]) -> (String, FileBlueprint) {
        (
            path.to_string(),
            FileBlueprint {
                path: path.to_string(),
                language: lang.to_string(),
                is_focused: true,
                symbols: vec![],
                dependencies: deps.iter().map(|s| (*s).to_string()).collect(),
                raw_bytes: 0,
                cache_hit: false,
            },
        )
    }

    #[test]
    fn resolves_underscore_rust_modules_without_stdlib_false_positives() {
        let files: BTreeMap<String, FileBlueprint> = [
            file(
                "src/main.rs",
                "rust",
                &["use crate::user_service::User;", "use std::io;"],
            ),
            file("src/user_service.rs", "rust", &[]),
            file("src/io.rs", "rust", &[]),
        ]
        .into_iter()
        .collect();

        let edges = build_dependency_graph(&files, Path::new("."));
        assert_eq!(
            edges,
            vec![DependencyEdge {
                from: "src/main.rs".into(),
                to: "src/user_service.rs".into()
            }]
        );
    }

    #[test]
    fn resolves_js_relative_and_ignores_external_packages() {
        let files: BTreeMap<String, FileBlueprint> = [
            file(
                "src/app.ts",
                "typescript",
                &[
                    "import React from 'react';",
                    "import { auth } from './auth';",
                ],
            ),
            file("src/auth/index.ts", "typescript", &[]),
            file("src/react.ts", "typescript", &[]),
        ]
        .into_iter()
        .collect();

        let edges = build_dependency_graph(&files, Path::new("."));
        assert_eq!(
            edges,
            vec![DependencyEdge {
                from: "src/app.ts".into(),
                to: "src/auth/index.ts".into()
            }]
        );
    }

    #[test]
    fn resolves_grouped_rust_use_statements() {
        let files: BTreeMap<String, FileBlueprint> = [
            file(
                "src/lib.rs",
                "rust",
                &["use crate::{cache::CacheEntry, model::Symbol};"],
            ),
            file("src/cache.rs", "rust", &[]),
            file("src/model.rs", "rust", &[]),
        ]
        .into_iter()
        .collect();

        let edges = build_dependency_graph(&files, Path::new("."));
        assert_eq!(
            edges,
            vec![
                DependencyEdge {
                    from: "src/lib.rs".into(),
                    to: "src/cache.rs".into()
                },
                DependencyEdge {
                    from: "src/lib.rs".into(),
                    to: "src/model.rs".into()
                },
            ]
        );
    }
}
