use crate::cli::{Cli, Format};
use crate::error::SkeltaError;
use serde::Deserialize;
use std::path::{Path, PathBuf};

pub const DEFAULT_MAX_FILE_SIZE: u64 = 1024 * 1024; // 1 MiB
pub const MAX_CONFIG_FILE_BYTES: u64 = 64 * 1024; // 64 KiB cap for repo-local .skelta.json

/// Optional repository-level config stored in `.skelta.json`.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct FileConfig {
    exclude: Vec<String>,
    include: Vec<String>,
    focus: Option<PathBuf>,
    depth_outside: Option<usize>,
    lang: Vec<String>,
    max_file_size: Option<String>,
    with_docs: Option<bool>,
    public_only: Option<bool>,
}

/// Resolved runtime configuration for `skelta::scan`.
#[derive(Debug, Clone)]
pub struct ScanConfig {
    pub root: PathBuf,
    pub format: Format,
    pub exclude: Vec<String>,
    pub include: Vec<String>,
    pub focus: Option<PathBuf>,
    pub depth_outside: usize,
    pub languages: Vec<String>,
    pub max_file_size: u64,
    pub jobs: usize,
    pub no_cache: bool,
    pub cache_dir: Option<PathBuf>,
    pub hidden: bool,
    pub no_ignore: bool,
    pub with_docs: bool,
    pub public_only: bool,
    pub line_numbers: bool,
    pub absolute_paths: bool,
    pub strict: bool,
    pub verbose: bool,
}

impl ScanConfig {
    /// Build configuration from CLI flags merged with optional `<root>/.skelta.json`.
    pub fn from_cli(cli: &Cli) -> Result<Self, SkeltaError> {
        let root_meta =
            std::fs::metadata(&cli.path).map_err(|_| SkeltaError::InvalidRoot(cli.path.clone()))?;
        let config_dir = if root_meta.is_dir() {
            cli.path.as_path()
        } else {
            cli.path.parent().unwrap_or_else(|| Path::new("."))
        };

        let file_cfg = load_file_config(&config_dir.join(".skelta.json"))?;

        let mut exclude = file_cfg.exclude;
        exclude.extend(cli.exclude.iter().cloned());

        let mut include = file_cfg.include;
        include.extend(cli.include.iter().cloned());

        let focus = cli.focus.clone().or(file_cfg.focus);
        let depth_outside = if cli.focus.is_some() {
            cli.depth_outside
        } else {
            file_cfg.depth_outside.unwrap_or(cli.depth_outside)
        };

        let languages = if cli.lang.is_empty() {
            file_cfg.lang
        } else {
            cli.lang.clone()
        };

        let cli_max = parse_byte_size(&cli.max_file_size)?;
        let max_file_size = match file_cfg.max_file_size.as_deref() {
            // Repo-local .skelta.json may only tighten (lower) the CLI limit, never raise it.
            Some(cfg_str) => parse_byte_size(cfg_str)?.min(cli_max),
            None => cli_max,
        };

        Ok(Self {
            root: cli.path.clone(),
            format: cli.format,
            exclude,
            include,
            focus,
            depth_outside,
            languages,
            max_file_size,
            jobs: cli.jobs,
            no_cache: cli.no_cache || cli.format == Format::TreeOnly,
            cache_dir: cli.cache_dir.clone(),
            hidden: cli.hidden,
            no_ignore: cli.no_ignore,
            with_docs: cli.with_docs || file_cfg.with_docs.unwrap_or(false),
            public_only: cli.public_only || file_cfg.public_only.unwrap_or(false),
            line_numbers: !cli.no_line_numbers,
            absolute_paths: cli.absolute_paths,
            strict: cli.strict,
            verbose: cli.verbose,
        })
    }
}

fn load_file_config(path: &Path) -> Result<FileConfig, SkeltaError> {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return Ok(FileConfig::default());
    };
    // Never follow symlinks when loading repo-local config.
    if meta.file_type().is_symlink() || !meta.is_file() {
        return Ok(FileConfig::default());
    }
    if meta.len() > MAX_CONFIG_FILE_BYTES {
        return Err(SkeltaError::InvalidConfig(format!(
            "config file '{}' exceeds {MAX_CONFIG_FILE_BYTES} bytes limit",
            path.display()
        )));
    }
    let content = std::fs::read_to_string(path)?;
    serde_json::from_str(&content).map_err(|e| {
        SkeltaError::InvalidConfig(format!("failed to parse '{}': {e}", path.display()))
    })
}

/// Parse human-readable byte sizes such as `512K`, `2M`, `1G`, or `1048576`.
pub fn parse_byte_size(input: &str) -> Result<u64, SkeltaError> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err(SkeltaError::InvalidConfig(
            "max-file-size cannot be empty".to_string(),
        ));
    }

    let upper = trimmed.to_ascii_uppercase();
    let (num_str, mult) = if let Some(s) = upper.strip_suffix("KB") {
        (s, 1024u64)
    } else if let Some(s) = upper.strip_suffix("MB") {
        (s, 1024 * 1024)
    } else if let Some(s) = upper.strip_suffix("GB") {
        (s, 1024 * 1024 * 1024)
    } else if let Some(s) = upper.strip_suffix('K') {
        (s, 1024)
    } else if let Some(s) = upper.strip_suffix('M') {
        (s, 1024 * 1024)
    } else if let Some(s) = upper.strip_suffix('G') {
        (s, 1024 * 1024 * 1024)
    } else if let Some(s) = upper.strip_suffix('B') {
        (s, 1)
    } else {
        (upper.as_str(), 1)
    };

    let base: u64 = num_str
        .trim()
        .parse()
        .map_err(|_| SkeltaError::InvalidConfig(format!("invalid byte size '{input}'")))?;

    base.checked_mul(mult)
        .ok_or_else(|| SkeltaError::InvalidConfig(format!("byte size '{input}' overflows u64")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_byte_sizes() {
        assert_eq!(parse_byte_size("1024").unwrap(), 1024);
        assert_eq!(parse_byte_size("512K").unwrap(), 512 * 1024);
        assert_eq!(parse_byte_size("1m").unwrap(), 1024 * 1024);
        assert_eq!(parse_byte_size("2MB").unwrap(), 2 * 1024 * 1024);
        assert!(parse_byte_size("").is_err());
        assert!(parse_byte_size("abcM").is_err());
    }
}
