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

    let mut buffer = Vec::with_capacity(8192);
    render_blueprint(
        &blueprint,
        cli.format,
        RenderOptions {
            line_numbers: config.line_numbers,
        },
        &mut buffer,
    )
    .context("Failed to render blueprint")?;

    let output_bytes = buffer.len() as u64;

    if let Some(out_path) = &cli.out {
        write_file_atomic(out_path, &buffer)
            .with_context(|| format!("Failed to write output file '{}'", out_path.display()))?;
    } else {
        let stdout = io::stdout();
        let mut handle = BufWriter::new(stdout.lock());
        if let Err(err) = handle.write_all(&buffer).and_then(|()| handle.flush()) {
            if err.kind() == io::ErrorKind::BrokenPipe {
                return Ok(());
            }
            return Err(err).context("Failed to write to stdout");
        }
    }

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

fn write_file_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent)?;

    let mut tmp = NamedTempFile::new_in(parent)?;
    tmp.write_all(bytes)?;
    tmp.flush()?;
    tmp.persist(path).map_err(|e| e.error)?;
    Ok(())
}
