# Skelta

Skelta is a fast, security-hardened CLI tool and Rust library that flattens a codebase into a compact structural blueprint (`agent-md`, `agent-json`, `agent-xml`, or `tree-only`). It strips implementation bodies and extracts imports, hierarchical signatures, line numbers, optional docstrings, and a local dependency graph so AI coding agents can navigate large repositories using far fewer tokens.

## Why Skelta?

- **Body-Stripped Structural Blueprints:** Retains module imports, type/class/trait hierarchies, function/method signatures, line numbers, and optional docstrings while stripping function bodies and secret constant literals.
- **AST + Structural Parsing:** Uses `tree-sitter` for Rust, Python, Go, and JavaScript (with an iterative, depth-bounded traversal that prevents stack overflows), plus a brace- and comment-aware structural extractor for TypeScript/TSX and C-style/scripting languages.
- **Parallel Speed:** Combines `ignore`'s multi-threaded directory walker with `rayon` work-stealing parallelism across CPU cores.
- **Safe External Caching:** Stores versioned, atomically written caches outside the scanned directory (in your OS user cache directory) using nanosecond mtime + size + SHA-256 verification—immune to repo-planted symlink overwrites and cache poisoning.
- **Accurate `.gitignore` & Focus Control:** Respects `.gitignore`, `.ignore`, and `.skeltaignore` even outside `.git` repositories, and supports `--focus` (component-safe path matching) with `--depth-outside`.
- **Injection-Hardened Output:** Escapes untrusted filenames/symbols, uses dynamic Markdown fences, normalizes paths relative to the scan root, and labels extracted blocks as untrusted repository data.

## How it works?

Think of Skelta as a **code X-ray** for AI tools. Instead of reading every line inside your functions, it extracts only the skeleton of your codebase in five simple steps:

```mermaid
flowchart LR
    A["1. Discover Files\n(.gitignore & --focus)"] --> B{"2. Check Cache\n(mtime + size + SHA-256)"}
    B -->|Cache Hit| E["5. Render Output\n(MD / JSON / XML / Tree)"]
    B -->|Cache Miss| C["3. Parse & Strip Bodies\n(tree-sitter / Scanner)"]
    C --> D["4. Resolve Local Graph\n(Imports & Modules)"]
    D --> E
```

1. **Discover Files:** Skelta walks your project folder in parallel, automatically skipping ignored paths (`.gitignore`, `.ignore`, `.skeltaignore`), oversized files, binary files, and minified bundles. If `--focus` is set, only files inside the focused path are queued for full extraction.
2. **Check External Cache:** Before parsing a file, Skelta checks an external cache stored in your OS cache directory. If the file's nanosecond timestamp, size, or SHA-256 hash has not changed since the last run, it reuses the saved skeleton.
3. **Parse & Strip Bodies:** For new or modified files, `tree-sitter` (or the structural scanner) extracts imports, classes, structs, traits, function signatures, line numbers, and optional docstrings—while throwing away function bodies and secret constant values.
4. **Resolve Local Graph:** Skelta matches imports and module declarations (`use crate::...`, `./auth`, Python relative imports, Go packages) to build a clean local dependency graph between files in your project.
5. **Render Output:** Everything is sanitized against Markdown/XML/Mermaid injection and streamed out as `agent-md`, `agent-json`, `agent-xml`, or `tree-only`.

## Language Support

| Category | Languages | Parser |
|---|---|---|
| **Full AST (`tree-sitter`)** | Rust (`.rs`), Python (`.py`, `.pyi`), Go (`.go`), JavaScript (`.js`, `.jsx`, `.mjs`, `.cjs`) | Native `tree-sitter` grammar (iterative cursor) |
| **Structural Scanner** | TypeScript / TSX (`.ts`, `.mts`, `.cts`, `.tsx`), Java, C, C++, C#, PHP, Swift, Kotlin, Scala, Dart, Zig, Ruby, Lua, Shell, PowerShell | Brace-, comment-, and string-aware structural extractor |

## Installation

### Prerequisites
- [Rust](https://rustup.rs/) (MSRV `1.88+`)

### Build from Source
```bash
git clone https://github.com/femas66/skelta.git
cd skelta
cargo install --path .
```

## Output Formats

- **`agent-md` (Default):** Compact Markdown with fenced code blocks per file, hierarchical `impl`/`class` methods, line numbers, optional Mermaid dependency graph, and diagnostics.
- **`agent-json`:** Versioned JSON (`schema_version: 2`) with structured symbols, dependency edges, diagnostics, and scan stats.
- **`agent-xml`:** XML tags (`<skelta_blueprint>`, `<file>`, `<symbol>`) suited for long-context LLM prompts.
- **`tree-only`:** Deterministic, box-drawn directory tree (`├──`, `└──`, `│`).

### Example Output (`agent-md`)

````markdown
<!-- skelta v0.2.0 | root: my-app | files: 2 (focused: 2) | bodies stripped. ... -->

# Project Blueprint: my-app

- **Files:** 2 total (2 focused, 0 out-of-focus) | **Symbols:** 3 | **Local Edges:** 1

## Structural Blueprint

### src/user_service.rs
```rust
/// Service docs
pub fn create_user()  // L2
```
````

## Usage

```bash
# Basic blueprint to stdout (agent-md)
skelta ./my-project

# Save structured JSON with docstrings and scan stats
skelta ./backend -f agent-json --with-docs --stats -o blueprint.json

# Public API surface only for Rust and TypeScript files
skelta . --public-only --lang rust,ts

# Focus on a module with shallow outside tree
skelta . --focus src/auth --depth-outside 1

# Deterministic directory tree
skelta . -f tree-only

# View all options
skelta --help
```

## Key CLI Options

| Flag | Default | Description |
|---|---|---|
| `-f, --format` | `agent-md` | `agent-md`, `agent-json`, `agent-xml`, or `tree-only` |
| `-o, --out <PATH>` | stdout | Write output atomically to a file |
| `-e, --exclude <GLOB>` | — | Exclude glob patterns (fails closed on invalid pattern) |
| `-i, --include <GLOB>` | — | Include only files matching glob patterns |
| `--focus <PATH>` | — | Full detail inside path; out-of-focus files listed concisely |
| `--depth-outside <N>` | `2` | Max directory depth outside `--focus` |
| `--lang <LIST>` | all | Comma-separated language filter (e.g. `rust,ts,python`) |
| `--max-file-size <SIZE>` | `1M` | Skip files larger than size (`512K`, `1M`, `2097152`) |
| `--with-docs` | `false` | Include one-line docstring summaries |
| `--public-only` | `false` | Emit only public / exported symbols |
| `--no-line-numbers` | `false` | Omit `// L<n>` line numbers in text outputs |
| `--no-cache` | `false` | Disable external cache read/write |
| `--cache-dir <DIR>` | OS cache dir | Override external cache directory |
| `--clear-cache` | `false` | Remove cached data for target root and exit |
| `--strict` | `false` | Exit non-zero if any file fails to read or parse |
| `--stats` | `false` | Print file counts, cache hits, byte reduction, and timing to stderr |

Project defaults can also be placed in an optional `.skelta.json` at the scan root (CLI flags take precedence).

## Caching & Security Notes

- Cache files are stored outside your repository (e.g. `~/.cache/skelta/` on Linux, `~/Library/Caches/skelta/` on macOS), keyed by a hash of the canonical project root and invalidated automatically on version/schema upgrades.
- Symlinked cache targets, oversized files, binary files, and minified bundles are safely skipped or rejected.
- Extracted output originates from repository source files. Treat extracted symbol text and file paths as untrusted input when passing blueprints to autonomous agents.

## License

This project is licensed under the MIT License.
