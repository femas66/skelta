use crate::diagnostics::Diagnostic;
use crate::error::SkeltaError;
use crate::model::Symbol;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use tempfile::NamedTempFile;

pub const CACHE_SCHEMA_VERSION: u32 = 2;
pub const TOOL_VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheEntry {
    pub sha256: String,
    pub modified_ns: u128,
    pub file_size: u64,
    pub language: String,
    pub symbols: Vec<Symbol>,
    #[serde(default)]
    pub dependencies: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CacheFile {
    pub schema_version: u32,
    pub tool_version: String,
    pub root: String,
    #[serde(default)]
    pub entries: BTreeMap<String, CacheEntry>,
}

impl CacheFile {
    pub fn empty(canonical_root: &Path) -> Self {
        Self {
            schema_version: CACHE_SCHEMA_VERSION,
            tool_version: TOOL_VERSION.to_string(),
            root: canonical_root.to_string_lossy().to_string(),
            entries: BTreeMap::new(),
        }
    }
}

/// Resolve the external cache file path for a canonicalized scan root.
///
/// Cache files are stored outside the target repository (in the user's cache directory
/// unless `--cache-dir` is explicitly given) to prevent symlink overwrite and cache-poisoning
/// attacks from untrusted repositories.
pub fn resolve_cache_path(
    canonical_root: &Path,
    custom_cache_dir: Option<&Path>,
) -> Result<PathBuf, SkeltaError> {
    let base = match custom_cache_dir {
        Some(dir) => dir.to_path_buf(),
        None => dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("skelta"),
    };

    let mut hasher = Sha256::new();
    hasher.update(canonical_root.to_string_lossy().as_bytes());
    let digest = format!("{:x}", hasher.finalize());
    let filename = format!("{}.json", &digest[..24]);
    Ok(base.join(filename))
}

/// Delete the external cache file for the given root if it exists (and is not a symlink).
pub fn clear_cache(
    canonical_root: &Path,
    custom_cache_dir: Option<&Path>,
) -> Result<bool, SkeltaError> {
    let path = resolve_cache_path(canonical_root, custom_cache_dir)?;
    match std::fs::symlink_metadata(&path) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(SkeltaError::Cache {
                    path,
                    message: "refusing to remove symlinked cache path".to_string(),
                });
            }
            std::fs::remove_file(&path).map_err(|e| SkeltaError::Cache {
                path,
                message: e.to_string(),
            })?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(SkeltaError::Cache {
            path,
            message: e.to_string(),
        }),
    }
}

/// Load cache safely, rejecting symlinks and invalidating mismatched schema/tool versions.
pub fn load_cache(path: &Path, canonical_root: &Path) -> (CacheFile, Option<Diagnostic>) {
    let empty = CacheFile::empty(canonical_root);

    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (empty, None),
        Err(e) => {
            return (
                empty,
                Some(Diagnostic::warning(
                    None,
                    format!("failed to stat cache '{}': {e}", path.display()),
                )),
            );
        }
    };

    if meta.file_type().is_symlink() || !meta.is_file() {
        return (
            empty,
            Some(Diagnostic::warning(
                None,
                format!(
                    "ignoring unsafe cache path '{}' (symlink or non-regular file)",
                    path.display()
                ),
            )),
        );
    }

    let raw = match std::fs::read_to_string(path) {
        Ok(s) => s,
        Err(e) => {
            return (
                empty,
                Some(Diagnostic::warning(
                    None,
                    format!("failed to read cache '{}': {e}", path.display()),
                )),
            );
        }
    };

    let parsed: CacheFile = match serde_json::from_str(&raw) {
        Ok(c) => c,
        Err(e) => {
            return (
                empty,
                Some(Diagnostic::warning(
                    None,
                    format!("resetting corrupted cache '{}': {e}", path.display()),
                )),
            );
        }
    };

    let expected_root = canonical_root.to_string_lossy();
    if parsed.schema_version != CACHE_SCHEMA_VERSION
        || parsed.tool_version != TOOL_VERSION
        || parsed.root != expected_root.as_ref()
    {
        return (
            empty,
            Some(Diagnostic::info(
                None,
                "invalidated stale cache from an older schema or version",
            )),
        );
    }

    (parsed, None)
}

/// Save cache atomically via temp file + rename so symlinks are never followed and partial writes never occur.
pub fn save_cache_atomic(path: &Path, cache: &CacheFile) -> Result<(), SkeltaError> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        return Err(SkeltaError::Cache {
            path: path.to_path_buf(),
            message: "refusing to overwrite symlinked cache target".to_string(),
        });
    }

    let parent = path.parent().ok_or_else(|| SkeltaError::Cache {
        path: path.to_path_buf(),
        message: "cache path has no parent directory".to_string(),
    })?;

    std::fs::create_dir_all(parent).map_err(|e| SkeltaError::Cache {
        path: path.to_path_buf(),
        message: format!("failed to create cache directory: {e}"),
    })?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
    }

    let mut tmp = NamedTempFile::new_in(parent).map_err(|e| SkeltaError::Cache {
        path: path.to_path_buf(),
        message: format!("failed to create temp cache file: {e}"),
    })?;

    serde_json::to_writer(&mut tmp, cache)?;
    tmp.persist(path).map_err(|e| SkeltaError::Cache {
        path: path.to_path_buf(),
        message: format!("failed to persist cache atomically: {}", e.error),
    })?;

    Ok(())
}

/// Compute SHA-256 hex digest of raw file bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    format!("{:x}", hasher.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn external_cache_roundtrip_and_version_invalidation() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir_all(&root).unwrap();
        let cache_dir = dir.path().join("cache");

        let cache_path = resolve_cache_path(&root, Some(&cache_dir)).unwrap();
        assert!(!cache_path.starts_with(&root));

        let mut cache = CacheFile::empty(&root);
        cache.entries.insert(
            "src/main.rs".into(),
            CacheEntry {
                sha256: "abc".into(),
                modified_ns: 123,
                file_size: 45,
                language: "rust".into(),
                symbols: vec![],
                dependencies: vec!["std::io".into()],
            },
        );
        save_cache_atomic(&cache_path, &cache).unwrap();

        let (loaded, diag) = load_cache(&cache_path, &root);
        assert!(diag.is_none());
        assert_eq!(loaded.entries.len(), 1);

        let mut old_schema = loaded;
        old_schema.schema_version = 1;
        save_cache_atomic(&cache_path, &old_schema).unwrap();
        let (invalidated, diag2) = load_cache(&cache_path, &root);
        assert!(invalidated.entries.is_empty());
        assert!(diag2.is_some());
    }

    #[cfg(unix)]
    #[test]
    fn refuses_symlinked_cache_file() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().join("project");
        let victim = dir.path().join("victim.txt");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(&victim, "DO NOT OVERWRITE").unwrap();

        let cache_dir = dir.path().join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();
        let cache_path = resolve_cache_path(&root, Some(&cache_dir)).unwrap();
        std::os::unix::fs::symlink(&victim, &cache_path).unwrap();

        let (loaded, diag) = load_cache(&cache_path, &root);
        assert!(loaded.entries.is_empty());
        assert!(diag.is_some());

        let res = save_cache_atomic(&cache_path, &CacheFile::empty(&root));
        assert!(res.is_err());
        assert_eq!(
            std::fs::read_to_string(&victim).unwrap(),
            "DO NOT OVERWRITE"
        );
    }
}
