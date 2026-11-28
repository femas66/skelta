use clap::{
    Parser, ValueEnum,
    builder::styling::{AnsiColor, Effects, Styles},
};
use std::path::PathBuf;

fn cli_styles() -> Styles {
    Styles::styled()
        .header(AnsiColor::Green.on_default() | Effects::BOLD)
        .usage(AnsiColor::Magenta.on_default() | Effects::BOLD)
        .literal(AnsiColor::Cyan.on_default() | Effects::BOLD)
        .placeholder(AnsiColor::Yellow.on_default())
        .error(AnsiColor::Red.on_default() | Effects::BOLD)
        .valid(AnsiColor::Green.on_default() | Effects::BOLD)
        .invalid(AnsiColor::Yellow.on_default())
}

/// Output format for the generated codebase blueprint.
#[derive(ValueEnum, Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    AgentMd,
    AgentJson,
    AgentXml,
    TreeOnly,
}

#[derive(Parser, Debug)]
#[command(
    name = "skelta",
    version,
    about = "A fast, security-hardened code structural blueprinter for AI agents",
    long_about = "Skelta extracts structural code blueprints (imports, signatures, optional docstrings, and local dependency graphs) while stripping function bodies to minimize LLM context tokens."
)]
#[command(styles = cli_styles())]
pub struct Cli {
    /// Target directory or file to scan
    #[arg(default_value = ".")]
    pub path: PathBuf,

    /// Output format
    #[arg(short, long, value_enum, default_value_t = Format::AgentMd)]
    pub format: Format,

    /// Write output to file atomically instead of stdout
    #[arg(short, long, value_name = "PATH")]
    pub out: Option<PathBuf>,

    /// Exclude glob pattern(s) (fail-closed if invalid)
    #[arg(short, long, value_name = "GLOB")]
    pub exclude: Vec<String>,

    /// Include only files matching glob pattern(s)
    #[arg(short, long, value_name = "GLOB")]
    pub include: Vec<String>,

    /// Focus full extraction on a specific subdirectory or file inside the scan root
    #[arg(long, value_name = "PATH")]
    pub focus: Option<PathBuf>,

    /// Maximum directory depth to keep outside --focus
    #[arg(long, default_value_t = 2)]
    pub depth_outside: usize,

    /// Restrict scan to specific languages (e.g. --lang rust,ts,python)
    #[arg(long, value_delimiter = ',')]
    pub lang: Vec<String>,

    /// Maximum file size to parse (e.g. 512K, 1M, 2097152)
    #[arg(long, default_value = "1M")]
    pub max_file_size: String,

    /// Number of worker threads (0 = auto)
    #[arg(short = 'j', long, default_value_t = 0)]
    pub jobs: usize,

    /// Disable reading and writing the external cache
    #[arg(long)]
    pub no_cache: bool,

    /// Custom directory for cache files (defaults to user cache directory)
    #[arg(long, value_name = "DIR")]
    pub cache_dir: Option<PathBuf>,

    /// Clear cached blueprint data for the target path and exit
    #[arg(long)]
    pub clear_cache: bool,

    /// Include hidden dotfiles and dot-directories
    #[arg(long)]
    pub hidden: bool,

    /// Do not respect .gitignore / .ignore / .skeltaignore rules
    #[arg(long)]
    pub no_ignore: bool,

    /// Include one-line docstring summaries when available
    #[arg(long)]
    pub with_docs: bool,

    /// Emit only public / exported symbols
    #[arg(long)]
    pub public_only: bool,

    /// Omit line numbers from rendered signatures
    #[arg(long)]
    pub no_line_numbers: bool,

    /// Display absolute paths instead of paths relative to scan root
    #[arg(long)]
    pub absolute_paths: bool,

    /// Exit with non-zero status if any file fails to read or parse
    #[arg(long)]
    pub strict: bool,

    /// Print scan and token-reduction statistics to stderr
    #[arg(long)]
    pub stats: bool,

    /// Suppress non-fatal warnings on stderr
    #[arg(short, long)]
    pub quiet: bool,

    /// Enable verbose diagnostic logging on stderr
    #[arg(short, long)]
    pub verbose: bool,
}
