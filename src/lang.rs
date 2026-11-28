use std::path::Path;

/// Supported language parsers and structural fallback modes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LanguageId {
    Rust,
    Python,
    Go,
    JavaScript,
    TypeScript,
    Tsx,
    CStyleFallback(&'static str),
    ScriptFallback(&'static str),
}

/// Metadata describing a supported source language.
#[derive(Debug, Clone, Copy)]
pub struct LanguageSpec {
    pub id: LanguageId,
    pub name: &'static str,
    pub fence: &'static str,
    pub aliases: &'static [&'static str],
    pub extensions: &'static [&'static str],
}

static LANGUAGES: &[LanguageSpec] = &[
    LanguageSpec {
        id: LanguageId::Rust,
        name: "rust",
        fence: "rust",
        aliases: &["rs", "rust"],
        extensions: &["rs"],
    },
    LanguageSpec {
        id: LanguageId::Python,
        name: "python",
        fence: "python",
        aliases: &["py", "python"],
        extensions: &["py", "pyi"],
    },
    LanguageSpec {
        id: LanguageId::Go,
        name: "go",
        fence: "go",
        aliases: &["go", "golang"],
        extensions: &["go"],
    },
    LanguageSpec {
        id: LanguageId::JavaScript,
        name: "javascript",
        fence: "javascript",
        aliases: &["js", "javascript"],
        extensions: &["js", "jsx", "mjs", "cjs"],
    },
    LanguageSpec {
        id: LanguageId::TypeScript,
        name: "typescript",
        fence: "typescript",
        aliases: &["ts", "typescript"],
        extensions: &["ts", "mts", "cts"],
    },
    LanguageSpec {
        id: LanguageId::Tsx,
        name: "tsx",
        fence: "tsx",
        aliases: &["tsx", "ts", "typescript"],
        extensions: &["tsx"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("java"),
        name: "java",
        fence: "java",
        aliases: &["java"],
        extensions: &["java"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("c"),
        name: "c",
        fence: "c",
        aliases: &["c"],
        extensions: &["c", "h"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("cpp"),
        name: "cpp",
        fence: "cpp",
        aliases: &["cpp", "c++", "cc", "cxx"],
        extensions: &["cpp", "cc", "cxx", "hpp", "hh", "hxx"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("csharp"),
        name: "csharp",
        fence: "csharp",
        aliases: &["cs", "csharp", "c#"],
        extensions: &["cs"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("php"),
        name: "php",
        fence: "php",
        aliases: &["php"],
        extensions: &["php"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("swift"),
        name: "swift",
        fence: "swift",
        aliases: &["swift"],
        extensions: &["swift"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("kotlin"),
        name: "kotlin",
        fence: "kotlin",
        aliases: &["kt", "kotlin"],
        extensions: &["kt", "kts"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("scala"),
        name: "scala",
        fence: "scala",
        aliases: &["scala"],
        extensions: &["scala"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("dart"),
        name: "dart",
        fence: "dart",
        aliases: &["dart"],
        extensions: &["dart"],
    },
    LanguageSpec {
        id: LanguageId::CStyleFallback("zig"),
        name: "zig",
        fence: "zig",
        aliases: &["zig"],
        extensions: &["zig"],
    },
    LanguageSpec {
        id: LanguageId::ScriptFallback("ruby"),
        name: "ruby",
        fence: "ruby",
        aliases: &["rb", "ruby"],
        extensions: &["rb"],
    },
    LanguageSpec {
        id: LanguageId::ScriptFallback("lua"),
        name: "lua",
        fence: "lua",
        aliases: &["lua"],
        extensions: &["lua"],
    },
    LanguageSpec {
        id: LanguageId::ScriptFallback("shell"),
        name: "shell",
        fence: "bash",
        aliases: &["sh", "bash", "zsh", "shell"],
        extensions: &["sh", "bash", "zsh"],
    },
    LanguageSpec {
        id: LanguageId::ScriptFallback("powershell"),
        name: "powershell",
        fence: "powershell",
        aliases: &["ps1", "powershell"],
        extensions: &["ps1"],
    },
];

/// Detect language metadata from file extension.
pub fn detect_language(path: &Path) -> Option<&'static LanguageSpec> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    LANGUAGES
        .iter()
        .find(|spec| spec.extensions.iter().any(|&e| e == ext))
}

/// Check whether a language spec satisfies a user `--lang` filter list.
pub fn matches_lang_filter(spec: &LanguageSpec, filters: &[String]) -> bool {
    if filters.is_empty() {
        return true;
    }
    filters.iter().any(|f| {
        let f_norm = f.trim().to_ascii_lowercase();
        spec.aliases.iter().any(|&a| a == f_norm)
    })
}

/// Return the tree-sitter grammar for languages with native AST support.
pub fn tree_sitter_language(id: LanguageId) -> Option<tree_sitter::Language> {
    match id {
        LanguageId::Rust => Some(tree_sitter_rust::LANGUAGE.into()),
        LanguageId::Python => Some(tree_sitter_python::LANGUAGE.into()),
        LanguageId::Go => Some(tree_sitter_go::LANGUAGE.into()),
        LanguageId::JavaScript => Some(tree_sitter_javascript::LANGUAGE.into()),
        // TypeScript/TSX use the TS-aware structural extractor instead of JS-only grammar
        // so interfaces, type aliases, enums, and type annotations are never broken by ERROR nodes.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_extensions_and_filters() {
        let rs = detect_language(Path::new("src/main.rs")).unwrap();
        assert_eq!(rs.id, LanguageId::Rust);
        assert!(matches_lang_filter(rs, &["rs".into()]));
        assert!(!matches_lang_filter(rs, &["python".into()]));

        let ts = detect_language(Path::new("app/user.mts")).unwrap();
        assert_eq!(ts.id, LanguageId::TypeScript);
        assert!(matches_lang_filter(ts, &["ts".into()]));

        assert!(detect_language(Path::new("README.md")).is_none());
    }

    #[test]
    fn tree_sitter_grammars_load_without_abi_mismatch() {
        for id in [
            LanguageId::Rust,
            LanguageId::Python,
            LanguageId::Go,
            LanguageId::JavaScript,
        ] {
            let lang = tree_sitter_language(id).expect("grammar missing");
            let mut parser = tree_sitter::Parser::new();
            parser
                .set_language(&lang)
                .unwrap_or_else(|e| panic!("ABI mismatch for {id:?}: {e}"));
        }
    }
}
