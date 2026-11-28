use anyhow::{Context, Result};
use clap::Parser;
use skelta::cache::clear_cache;
use skelta::cli::Cli;
use skelta::config::ScanConfig;
use skelta::diagnostics::DiagnosticSeverity;
use skelta::error::SkeltaError;
use skelta::render::{RenderOptions, render_blueprint};
use std::io::{self, BufWriter, Write};
use std::path::Path;
use tempfile::NamedTempFile;

fn main() {
    if let Err(err) = run() {
        eprintln!("Error: {err:#}");
        std::process::exit(1);
    }
}

fn run() -> Result<()> {
    let cli = Cli::parse();

    if cli.clear_cache {
        let canon = dunce::canonicalize(&cli.path)
            .map_err(|_| SkeltaError::InvalidRoot(cli.path.clone()))?;
        let removed = clear_cache(&canon, cli.cache_dir.as_deref())?;
        if !cli.quiet {
            if removed {
                eprintln!("Cleared cache for '{}'", canon.display());
            } else {
                eprintln!("No cache entry found for '{}'", canon.display());
            }
        }
        return Ok(());
    }

    let config = ScanConfig::from_cli(&cli)?;
    let blueprint = skelta::scan(&config)?;

    let render_opts = RenderOptions {
        line_numbers: config.line_numbers,
    };

    let output_bytes = if let Some(out_path) = &cli.out {
        write_blueprint_atomic(out_path, &blueprint, cli.format, render_opts)
            .with_context(|| format!("Failed to write output file '{}'", out_path.display()))?
    } else {
        let stdout = io::stdout();
        let mut writer = CountingWriter::new(BufWriter::new(stdout.lock()));
        let res = render_blueprint(&blueprint, cli.format, render_opts, &mut writer)
            .and_then(|()| writer.flush());
        if let Err(err) = res {
            if err.kind() == io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(err).context("Failed to write to stdout");
        }
        writer.bytes_written
    };

    if !cli.quiet {
        for diag in &blueprint.diagnostics {
            if diag.severity == DiagnosticSeverity::Info && !cli.verbose {
                continue;
            }
            match &diag.path {
                Some(p) => eprintln!("[{:?}] {}: {}", diag.severity, p, diag.message),
                None => eprintln!("[{:?}] {}", diag.severity, diag.message),
            }
        }
    }

    if cli.stats {
        let s = &blueprint.stats;
        let reduction_pct = if s.raw_bytes > 0 {
            100.0 * (1.0 - (output_bytes as f64 / s.raw_bytes as f64))
        } else {
            0.0
        };
        eprintln!(
            "skelta stats: {} files ({} focused, {} skipped), {} symbols, {} edges, cache {}/{} hits, {} -> {} bytes ({:.1}% reduction), {} ms",
            s.total_files,
            s.focused_files,
            s.skipped_files,
            s.total_symbols,
            blueprint.dependency_graph.len(),
            s.cache_hits,
            s.cache_hits + s.cache_misses,
            s.raw_bytes,
            output_bytes,
            reduction_pct,
            s.elapsed_ms
        );
    }

    Ok(())
}

struct CountingWriter<W> {
    inner: W,
    bytes_written: u64,
}

impl<W> CountingWriter<W> {
    fn new(inner: W) -> Self {
        Self {
            inner,
            bytes_written: 0,
        }
    }
}

impl<W: Write> Write for CountingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.bytes_written += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn write_blueprint_atomic(
    path: &Path,
    blueprint: &skelta::model::Blueprint,
    format: skelta::cli::Format,
    opts: RenderOptions,
) -> Result<u64> {
    if let Ok(meta) = std::fs::symlink_metadata(path)
        && meta.file_type().is_symlink()
    {
        anyhow::bail!(
            "refusing to overwrite symlinked output path '{}'",
            path.display()
        );
    }

    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    let tmp = NamedTempFile::new_in(parent)?;
    let mut writer = CountingWriter::new(BufWriter::new(tmp));
    render_blueprint(blueprint, format, opts, &mut writer)?;
    writer.flush()?;
    let bytes_written = writer.bytes_written;
    let tmp = writer.inner.into_inner().map_err(|e| e.into_error())?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(bytes_written)
}
