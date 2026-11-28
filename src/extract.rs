use crate::diagnostics::Diagnostic;
use crate::lang::{LanguageId, tree_sitter_language};
use crate::model::{Symbol, SymbolKind, Visibility};
use std::borrow::Cow;
use std::cell::RefCell;
use tree_sitter::{Node, Parser, TreeCursor};

pub const MAX_AST_DEPTH: usize = 512;
pub const MAX_SIGNATURE_LEN: usize = 400;
pub const MAX_DEP_LEN: usize = 300;
pub const MAX_DOC_LEN: usize = 160;

thread_local! {
    static THREAD_PARSER: RefCell<Parser> = RefCell::new(Parser::new());
}

/// Output of parsing a single file.
#[derive(Debug, Default)]
pub struct ExtractedFile {
    pub symbols: Vec<Symbol>,
    pub dependencies: Vec<String>,
    pub diagnostics: Vec<Diagnostic>,
}

/// Extract structural symbols and dependencies from file bytes without deep stack recursion.
pub fn extract_file(
    rel_path: &str,
    lang: LanguageId,
    bytes: &[u8],
    with_docs: bool,
) -> ExtractedFile {
    let mut out = ExtractedFile::default();

    if let Some(ts_lang) = tree_sitter_language(lang) {
        let parse_res = THREAD_PARSER.with(|cell| {
            let mut parser = cell.borrow_mut();
            parser
                .set_language(&ts_lang)
                .map(|()| parser.parse(bytes, None))
        });

        match parse_res {
            Err(err) => {
                out.diagnostics.push(Diagnostic::error(
                    Some(rel_path.to_string()),
                    format!("tree-sitter ABI error: {err}"),
                ));
                return out;
            }
            Ok(Some(tree)) => {
                extract_with_cursor(rel_path, lang, bytes, tree.walk(), with_docs, &mut out);
                return out;
            }
            Ok(None) => {
                out.diagnostics.push(Diagnostic::warning(
                    Some(rel_path.to_string()),
                    "tree-sitter failed to parse file; using structural fallback",
                ));
            }
        }
    }

    let text = String::from_utf8_lossy(bytes);
    extract_structural_fallback(lang, &text, with_docs, &mut out);
    out
}

#[derive(Debug)]
struct ContainerFrame {
    depth: usize,
    symbol: Symbol,
}

fn push_symbol(stack: &mut [ContainerFrame], top_symbols: &mut Vec<Symbol>, sym: Symbol) {
    if let Some(parent) = stack.last_mut() {
        parent.symbol.children.push(sym);
    } else {
        top_symbols.push(sym);
    }
}

fn pop_finished_containers(
    stack: &mut Vec<ContainerFrame>,
    top_symbols: &mut Vec<Symbol>,
    current_depth: usize,
) {
    while let Some(top) = stack.last() {
        if current_depth <= top.depth {
            let popped = stack.pop().expect("checked last");
            push_symbol(stack, top_symbols, popped.symbol);
        } else {
            break;
        }
    }
}

/// Iterative TreeCursor walk with explicit container stack and depth limit (immune to stack overflow).
fn extract_with_cursor(
    rel_path: &str,
    lang: LanguageId,
    bytes: &[u8],
    mut cursor: TreeCursor<'_>,
    with_docs: bool,
    out: &mut ExtractedFile,
) {
    let mut depth: usize = 0;
    let mut container_stack: Vec<ContainerFrame> = Vec::new();
    let mut depth_warned = false;

    'walk: loop {
        pop_finished_containers(&mut container_stack, &mut out.symbols, depth);

        let node = cursor.node();
        let kind = node.kind();
        let mut descend = true;

        match lang {
            LanguageId::Rust => {
                descend = handle_rust_node(
                    node,
                    kind,
                    depth,
                    bytes,
                    with_docs,
                    &mut container_stack,
                    &mut out.symbols,
                    &mut out.dependencies,
                );
            }
            LanguageId::Python => {
                descend = handle_python_node(
                    node,
                    kind,
                    depth,
                    bytes,
                    with_docs,
                    &mut container_stack,
                    &mut out.symbols,
                    &mut out.dependencies,
                );
            }
            LanguageId::Go => {
                descend = handle_go_node(
                    node,
                    kind,
                    bytes,
                    with_docs,
                    &mut container_stack,
                    &mut out.symbols,
                    &mut out.dependencies,
                );
            }
            LanguageId::JavaScript => {
                descend = handle_js_node(
                    node,
                    kind,
                    depth,
                    bytes,
                    with_docs,
                    &mut container_stack,
                    &mut out.symbols,
                    &mut out.dependencies,
                );
            }
            _ => {}
        }

        if descend && depth < MAX_AST_DEPTH && cursor.goto_first_child() {
            depth += 1;
            continue 'walk;
        }
        if descend && depth >= MAX_AST_DEPTH && !depth_warned {
            depth_warned = true;
            out.diagnostics.push(Diagnostic::warning(
                Some(rel_path.to_string()),
                format!("AST nesting exceeded {MAX_AST_DEPTH} levels; deeper subtrees skipped"),
            ));
        }

        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                break 'walk;
            }
            depth = depth.saturating_sub(1);
            pop_finished_containers(&mut container_stack, &mut out.symbols, depth);
        }
    }

    pop_finished_containers(&mut container_stack, &mut out.symbols, 0);
}

#[allow(clippy::too_many_arguments)]
fn handle_rust_node(
    node: Node<'_>,
    kind: &str,
    depth: usize,
    bytes: &[u8],
    with_docs: bool,
    stack: &mut Vec<ContainerFrame>,
    top: &mut Vec<Symbol>,
    deps: &mut Vec<String>,
) -> bool {
    match kind {
        "use_declaration" => {
            if let Some(txt) = slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_DEP_LEN) {
                deps.push(txt);
            }
            false
        }
        "mod_item" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            let raw = slice_raw(bytes, node.start_byte(), node.end_byte());
            let vis = rust_visibility(&raw);
            let doc = with_docs
                .then(|| collect_preceding_doc(node, bytes))
                .flatten();

            if let Some(body) = node.child_by_field_name("body") {
                let sig = slice_clean(
                    bytes,
                    node.start_byte(),
                    body.start_byte(),
                    MAX_SIGNATURE_LEN,
                )
                .unwrap_or_else(|| format!("mod {name}"));
                stack.push(ContainerFrame {
                    depth,
                    symbol: Symbol {
                        kind: SymbolKind::Mod,
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                });
                true
            } else {
                let sig = slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_SIGNATURE_LEN)
                    .unwrap_or_else(|| format!("mod {name};"));
                if !name.is_empty() {
                    deps.push(format!("mod {name};"));
                }
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: SymbolKind::Mod,
                        name,
                        signature: sig.trim_end_matches(';').trim().to_string(),
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
                false
            }
        }
        "function_item" | "function_signature_item" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |b| b.start_byte());
            if let Some(sig) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
                let sig = sig.trim_end_matches(';').trim().to_string();
                let sym_kind = if stack.is_empty() {
                    SymbolKind::Function
                } else {
                    SymbolKind::Method
                };
                let vis = if matches!(stack.last().map(|f| f.symbol.kind), Some(SymbolKind::Trait))
                {
                    Visibility::Public
                } else {
                    rust_visibility(&sig)
                };
                let doc = with_docs
                    .then(|| collect_preceding_doc(node, bytes))
                    .flatten();
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: sym_kind,
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
            }
            false
        }
        "struct_item" | "enum_item" | "union_item" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            if let Some(sig) = slice_without_line_comments(
                bytes,
                node.start_byte(),
                node.end_byte(),
                MAX_SIGNATURE_LEN,
            ) {
                let vis = rust_visibility(&sig);
                let doc = with_docs
                    .then(|| collect_preceding_doc(node, bytes))
                    .flatten();
                let sym_kind = match kind {
                    "struct_item" => SymbolKind::Struct,
                    "enum_item" => SymbolKind::Enum,
                    _ => SymbolKind::Other,
                };
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: sym_kind,
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
            }
            false
        }
        "trait_item" | "impl_item" => {
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |b| b.start_byte());
            if let Some(sig) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
                let name = child_text(node, "name", bytes)
                    .or_else(|| child_text(node, "type", bytes))
                    .unwrap_or_else(|| sig.clone());
                let vis = if kind == "impl_item" {
                    Visibility::Public
                } else {
                    rust_visibility(&sig)
                };
                let doc = with_docs
                    .then(|| collect_preceding_doc(node, bytes))
                    .flatten();
                stack.push(ContainerFrame {
                    depth,
                    symbol: Symbol {
                        kind: if kind == "trait_item" {
                            SymbolKind::Trait
                        } else {
                            SymbolKind::Impl
                        },
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                });
                true
            } else {
                false
            }
        }
        "type_item" | "const_item" | "static_item" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            // Strip value initializer (`= ...`) on const/static so secrets are never leaked.
            let end = if kind == "type_item" {
                node.end_byte()
            } else {
                node.child_by_field_name("value")
                    .map_or(node.end_byte(), |v| v.start_byte())
            };
            if let Some(sig) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
                let sig = sig.trim_end_matches(['=', ';']).trim().to_string();
                let vis = rust_visibility(&sig);
                let doc = with_docs
                    .then(|| collect_preceding_doc(node, bytes))
                    .flatten();
                let sym_kind = match kind {
                    "type_item" => SymbolKind::Type,
                    "const_item" => SymbolKind::Const,
                    _ => SymbolKind::Static,
                };
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: sym_kind,
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
            }
            false
        }
        "macro_definition" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            let doc = with_docs
                .then(|| collect_preceding_doc(node, bytes))
                .flatten();
            push_symbol(
                stack,
                top,
                Symbol {
                    kind: SymbolKind::Macro,
                    name: name.clone(),
                    signature: format!("macro_rules! {name}"),
                    doc,
                    visibility: Visibility::Public,
                    line: node.start_position().row as u32 + 1,
                    children: Vec::new(),
                },
            );
            false
        }
        _ => true,
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_python_node(
    node: Node<'_>,
    kind: &str,
    depth: usize,
    bytes: &[u8],
    with_docs: bool,
    stack: &mut Vec<ContainerFrame>,
    top: &mut Vec<Symbol>,
    deps: &mut Vec<String>,
) -> bool {
    match kind {
        "import_statement" | "import_from_statement" => {
            if let Some(txt) = slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_DEP_LEN) {
                deps.push(txt);
            }
            false
        }
        "decorated_definition" => {
            // Collect decorator lines and attach to inner function/class.
            let mut decorators = Vec::new();
            let mut target_node = None;
            let mut c = node.walk();
            for child in node.children(&mut c) {
                if child.kind() == "decorator" {
                    if let Some(d) = slice_clean(bytes, child.start_byte(), child.end_byte(), 120) {
                        decorators.push(d);
                    }
                } else if matches!(child.kind(), "function_definition" | "class_definition") {
                    target_node = Some(child);
                }
            }
            if let Some(target) = target_node {
                let prefix = if decorators.is_empty() {
                    String::new()
                } else {
                    format!("{} ", decorators.join(" "))
                };
                if target.kind() == "function_definition" {
                    emit_python_func(target, &prefix, bytes, with_docs, stack, top);
                    return false;
                } else {
                    emit_python_class(target, &prefix, depth, bytes, with_docs, stack);
                    // We handled the class header; descend only into its body.
                    return true;
                }
            }
            true
        }
        "function_definition" => {
            // Avoid double-emitting if parent is decorated_definition (handled above).
            if node
                .parent()
                .is_some_and(|p| p.kind() == "decorated_definition")
            {
                return false;
            }
            emit_python_func(node, "", bytes, with_docs, stack, top);
            false
        }
        "class_definition" => {
            if node
                .parent()
                .is_some_and(|p| p.kind() == "decorated_definition")
            {
                return true;
            }
            emit_python_class(node, "", depth, bytes, with_docs, stack);
            true
        }
        _ => true,
    }
}

fn emit_python_func(
    node: Node<'_>,
    decorator_prefix: &str,
    bytes: &[u8],
    with_docs: bool,
    stack: &mut [ContainerFrame],
    top: &mut Vec<Symbol>,
) {
    let name = child_text(node, "name", bytes).unwrap_or_default();
    let end = node
        .child_by_field_name("body")
        .map_or(node.end_byte(), |b| b.start_byte());
    if let Some(mut sig) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
        if !decorator_prefix.is_empty() {
            sig = truncate_clean(&format!("{decorator_prefix}{sig}"), MAX_SIGNATURE_LEN);
        }
        let doc = with_docs
            .then(|| python_body_docstring(node, bytes))
            .flatten();
        let vis = if name.starts_with('_') && !name.starts_with("__") {
            Visibility::Private
        } else {
            Visibility::Public
        };
        let sym_kind = if stack.is_empty() {
            SymbolKind::Function
        } else {
            SymbolKind::Method
        };
        push_symbol(
            stack,
            top,
            Symbol {
                kind: sym_kind,
                name,
                signature: sig,
                doc,
                visibility: vis,
                line: node.start_position().row as u32 + 1,
                children: Vec::new(),
            },
        );
    }
}

fn emit_python_class(
    node: Node<'_>,
    decorator_prefix: &str,
    depth: usize,
    bytes: &[u8],
    with_docs: bool,
    stack: &mut Vec<ContainerFrame>,
) {
    let name = child_text(node, "name", bytes).unwrap_or_default();
    let end = node
        .child_by_field_name("body")
        .map_or(node.end_byte(), |b| b.start_byte());
    if let Some(mut sig) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
        if !decorator_prefix.is_empty() {
            sig = truncate_clean(&format!("{decorator_prefix}{sig}"), MAX_SIGNATURE_LEN);
        }
        let doc = with_docs
            .then(|| python_body_docstring(node, bytes))
            .flatten();
        let vis = if name.starts_with('_') {
            Visibility::Private
        } else {
            Visibility::Public
        };
        stack.push(ContainerFrame {
            depth,
            symbol: Symbol {
                kind: SymbolKind::Class,
                name,
                signature: sig,
                doc,
                visibility: vis,
                line: node.start_position().row as u32 + 1,
                children: Vec::new(),
            },
        });
    }
}

fn handle_go_node(
    node: Node<'_>,
    kind: &str,
    bytes: &[u8],
    with_docs: bool,
    stack: &mut [ContainerFrame],
    top: &mut Vec<Symbol>,
    deps: &mut Vec<String>,
) -> bool {
    match kind {
        "import_declaration" => {
            if let Some(txt) = slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_DEP_LEN) {
                deps.push(txt);
            }
            false
        }
        "function_declaration" | "method_declaration" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |b| b.start_byte());
            if let Some(sig) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
                let vis = go_visibility(&name);
                let doc = with_docs
                    .then(|| collect_preceding_doc(node, bytes))
                    .flatten();
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: if kind == "method_declaration" {
                            SymbolKind::Method
                        } else {
                            SymbolKind::Function
                        },
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
            }
            false
        }
        "type_declaration" => {
            if let Some(sig) =
                slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_SIGNATURE_LEN)
            {
                let name = extract_go_type_name(&sig).unwrap_or_default();
                let vis = go_visibility(&name);
                let doc = with_docs
                    .then(|| collect_preceding_doc(node, bytes))
                    .flatten();
                let sym_kind = if sig.contains("interface") {
                    SymbolKind::Interface
                } else if sig.contains("struct") {
                    SymbolKind::Struct
                } else {
                    SymbolKind::Type
                };
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: sym_kind,
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
            }
            false
        }
        _ => true,
    }
}

#[allow(clippy::too_many_arguments)]
fn handle_js_node(
    node: Node<'_>,
    kind: &str,
    depth: usize,
    bytes: &[u8],
    with_docs: bool,
    stack: &mut Vec<ContainerFrame>,
    top: &mut Vec<Symbol>,
    deps: &mut Vec<String>,
) -> bool {
    let is_exported = node
        .parent()
        .is_some_and(|p| p.kind() == "export_statement");
    let export_prefix = if is_exported {
        let parent_raw = node
            .parent()
            .map(|p| slice_raw(bytes, p.start_byte(), node.start_byte()))
            .unwrap_or_default();
        if parent_raw.contains("default") {
            "export default "
        } else {
            "export "
        }
    } else {
        ""
    };

    match kind {
        "import_statement" => {
            if let Some(txt) = slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_DEP_LEN) {
                deps.push(txt);
            }
            false
        }
        "export_statement" => {
            // SECURITY FIX (SK-04): NEVER emit full export_statement (which leaks function bodies & secrets).
            // Only treat re-exports (`export ... from '...'`) as dependencies; descend into declarations.
            if node.child_by_field_name("source").is_some() {
                if let Some(txt) =
                    slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_DEP_LEN)
                {
                    deps.push(txt);
                }
                return false;
            }
            true
        }
        "function_declaration" | "generator_function_declaration" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |b| b.start_byte());
            if let Some(sig_core) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
                let sig = truncate_clean(&format!("{export_prefix}{sig_core}"), MAX_SIGNATURE_LEN);
                let doc = with_docs
                    .then(|| {
                        let doc_node = if is_exported {
                            node.parent().unwrap_or(node)
                        } else {
                            node
                        };
                        collect_preceding_doc(doc_node, bytes)
                    })
                    .flatten();
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: SymbolKind::Function,
                        name,
                        signature: sig,
                        doc,
                        visibility: if is_exported {
                            Visibility::Public
                        } else {
                            Visibility::Private
                        },
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
            }
            false
        }
        "class_declaration" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |b| b.start_byte());
            if let Some(sig_core) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
                let sig = truncate_clean(&format!("{export_prefix}{sig_core}"), MAX_SIGNATURE_LEN);
                let doc = with_docs
                    .then(|| {
                        let doc_node = if is_exported {
                            node.parent().unwrap_or(node)
                        } else {
                            node
                        };
                        collect_preceding_doc(doc_node, bytes)
                    })
                    .flatten();
                stack.push(ContainerFrame {
                    depth,
                    symbol: Symbol {
                        kind: SymbolKind::Class,
                        name,
                        signature: sig,
                        doc,
                        visibility: if is_exported {
                            Visibility::Public
                        } else {
                            Visibility::Private
                        },
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                });
                true
            } else {
                false
            }
        }
        "method_definition" => {
            let name = child_text(node, "name", bytes).unwrap_or_default();
            let end = node
                .child_by_field_name("body")
                .map_or(node.end_byte(), |b| b.start_byte());
            if let Some(sig) = slice_clean(bytes, node.start_byte(), end, MAX_SIGNATURE_LEN) {
                let doc = with_docs
                    .then(|| collect_preceding_doc(node, bytes))
                    .flatten();
                let vis = if name.starts_with('#') {
                    Visibility::Private
                } else {
                    Visibility::Public
                };
                push_symbol(
                    stack,
                    top,
                    Symbol {
                        kind: SymbolKind::Method,
                        name,
                        signature: sig,
                        doc,
                        visibility: vis,
                        line: node.start_position().row as u32 + 1,
                        children: Vec::new(),
                    },
                );
            }
            false
        }
        "lexical_declaration" | "variable_declaration" => {
            // Only extract top-level declarations (not inside a function body — we skip function bodies anyway).
            let mut c = node.walk();
            for child in node.children(&mut c) {
                if child.kind() == "variable_declarator" {
                    let var_name = child_text(child, "name", bytes).unwrap_or_default();
                    let value = child.child_by_field_name("value");

                    // Check for CommonJS require(...) dependency
                    if let Some(val) = value {
                        let val_txt = slice_raw(bytes, val.start_byte(), val.end_byte());
                        if val_txt.contains("require(")
                            && let Some(dep) =
                                slice_clean(bytes, node.start_byte(), node.end_byte(), MAX_DEP_LEN)
                        {
                            deps.push(dep);
                            return false;
                        }
                    }

                    let kw = slice_raw(bytes, node.start_byte(), child.start_byte());
                    let kw = kw.trim();

                    if let Some(val) = value
                        && matches!(val.kind(), "arrow_function" | "function_expression")
                    {
                        let body_start = val
                            .child_by_field_name("body")
                            .map_or(val.end_byte(), |b| b.start_byte());
                        if let Some(head) =
                            slice_clean(bytes, node.start_byte(), body_start, MAX_SIGNATURE_LEN)
                        {
                            let sig = truncate_clean(
                                &format!("{export_prefix}{head}"),
                                MAX_SIGNATURE_LEN,
                            );
                            let doc = with_docs
                                .then(|| collect_preceding_doc(node, bytes))
                                .flatten();
                            push_symbol(
                                stack,
                                top,
                                Symbol {
                                    kind: SymbolKind::Function,
                                    name: var_name,
                                    signature: sig,
                                    doc,
                                    visibility: if is_exported {
                                        Visibility::Public
                                    } else {
                                        Visibility::Private
                                    },
                                    line: node.start_position().row as u32 + 1,
                                    children: Vec::new(),
                                },
                            );
                        }
                    } else if is_exported && !var_name.is_empty() {
                        // Emit exported constant name WITHOUT initializer value so secrets never leak.
                        let sig = truncate_clean(
                            &format!("{export_prefix}{kw} {var_name}"),
                            MAX_SIGNATURE_LEN,
                        );
                        push_symbol(
                            stack,
                            top,
                            Symbol {
                                kind: SymbolKind::Const,
                                name: var_name,
                                signature: sig,
                                doc: None,
                                visibility: Visibility::Public,
                                line: node.start_position().row as u32 + 1,
                                children: Vec::new(),
                            },
                        );
                    }
                }
            }
            false
        }
        _ => true,
    }
}

/// Brace-depth and string/comment-aware structural extractor for TypeScript/TSX and fallback languages.
fn extract_structural_fallback(
    lang: LanguageId,
    text: &str,
    with_docs: bool,
    out: &mut ExtractedFile,
) {
    let lines: Vec<&str> = text.lines().collect();
    let is_ts = matches!(lang, LanguageId::TypeScript | LanguageId::Tsx);
    let is_script = matches!(lang, LanguageId::ScriptFallback(_));

    if is_script {
        extract_script_fallback(&lines, with_docs, out);
        return;
    }

    let mut brace_depth: usize = 0;
    let mut in_block_comment = false;
    let mut pending_doc: Option<String> = None;
    let mut container_stack: Vec<(usize, Symbol)> = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let raw_line = lines[i];
        let trimmed = raw_line.trim();

        // Track block comments cleanly
        if in_block_comment {
            if let Some(end_idx) = trimmed.find("*/") {
                in_block_comment = false;
                let cleaned = trimmed[..end_idx].trim_start_matches('*').trim();
                if with_docs && pending_doc.is_none() && !cleaned.is_empty() {
                    pending_doc = Some(truncate_clean(cleaned, MAX_DOC_LEN));
                }
            } else if with_docs && pending_doc.is_none() {
                let cleaned = trimmed.trim_start_matches('*').trim();
                if !cleaned.is_empty() {
                    pending_doc = Some(truncate_clean(cleaned, MAX_DOC_LEN));
                }
            }
            i += 1;
            continue;
        }

        if trimmed.is_empty() {
            pending_doc = None;
            i += 1;
            continue;
        }

        if let Some(after_open) = trimmed.strip_prefix("/*") {
            let is_doc = trimmed.starts_with("/**");
            if let Some(end_idx) = after_open.find("*/") {
                if with_docs && is_doc {
                    let inner = after_open[..end_idx].trim_start_matches('*').trim();
                    if !inner.is_empty() {
                        pending_doc = Some(truncate_clean(inner, MAX_DOC_LEN));
                    }
                }
            } else {
                in_block_comment = true;
                if with_docs && is_doc {
                    let inner = after_open.trim_start_matches('*').trim();
                    if !inner.is_empty() {
                        pending_doc = Some(truncate_clean(inner, MAX_DOC_LEN));
                    }
                }
            }
            i += 1;
            continue;
        }

        if trimmed.starts_with("//") {
            if with_docs && (trimmed.starts_with("///") || trimmed.starts_with("//")) {
                let cleaned = trimmed.trim_start_matches('/').trim();
                if !cleaned.is_empty() && pending_doc.is_none() {
                    pending_doc = Some(truncate_clean(cleaned, MAX_DOC_LEN));
                }
            }
            i += 1;
            continue;
        }

        // Update container stack when braces close
        let line_delta_close_first = leading_close_braces(trimmed);
        if line_delta_close_first > 0 {
            let new_depth = brace_depth.saturating_sub(line_delta_close_first);
            while let Some((c_depth, _)) = container_stack.last() {
                if new_depth <= *c_depth {
                    let (_, popped) = container_stack.pop().expect("checked");
                    if let Some((_, parent)) = container_stack.last_mut() {
                        parent.children.push(popped);
                    } else {
                        out.symbols.push(popped);
                    }
                } else {
                    break;
                }
            }
        }

        // Only inspect top-level (depth 0) or direct class/interface/namespace members (depth 1)
        let in_container = !container_stack.is_empty()
            && brace_depth == container_stack.last().map_or(0, |(d, _)| d + 1);
        if brace_depth == 0 || in_container {
            // Check imports / includes / re-exports
            if brace_depth == 0 && is_import_line(trimmed, is_ts) {
                let mut stmt = trimmed.to_string();
                let mut j = i;
                while !stmt.contains(';')
                    && !stmt.contains(" from ")
                    && !stmt.ends_with(')')
                    && j + 1 < lines.len()
                    && j - i < 10
                {
                    j += 1;
                    stmt.push(' ');
                    stmt.push_str(lines[j].trim());
                }
                if !is_ts || !stmt.starts_with("export ") || stmt.contains(" from ") {
                    out.dependencies.push(truncate_clean(&stmt, MAX_DEP_LEN));
                    pending_doc = None;
                    for line in &lines[i..=j] {
                        brace_depth = update_brace_depth(brace_depth, line);
                    }
                    i = j + 1;
                    continue;
                }
            }

            if let Some(parsed) =
                parse_c_or_ts_declaration(&lines, i, is_ts, in_container, pending_doc.take())
            {
                let consumed_end = parsed.end_line;
                let mut total_delta_text = String::new();
                for line in &lines[i..=consumed_end] {
                    total_delta_text.push_str(line);
                    total_delta_text.push(' ');
                }
                let next_depth = update_brace_depth(brace_depth, &total_delta_text);

                if parsed.is_container && next_depth > brace_depth {
                    container_stack.push((brace_depth, parsed.symbol));
                } else if let Some((_, parent)) = container_stack.last_mut() {
                    parent.children.push(parsed.symbol);
                } else {
                    out.symbols.push(parsed.symbol);
                }

                brace_depth = next_depth;
                while let Some((c_depth, _)) = container_stack.last() {
                    if brace_depth <= *c_depth {
                        let (_, popped) = container_stack.pop().expect("checked");
                        if let Some((_, parent)) = container_stack.last_mut() {
                            parent.children.push(popped);
                        } else {
                            out.symbols.push(popped);
                        }
                    } else {
                        break;
                    }
                }
                i = consumed_end + 1;
                continue;
            }
        }

        pending_doc = None;
        brace_depth = update_brace_depth(brace_depth, trimmed);
        while let Some((c_depth, _)) = container_stack.last() {
            if brace_depth <= *c_depth {
                let (_, popped) = container_stack.pop().expect("checked");
                if let Some((_, parent)) = container_stack.last_mut() {
                    parent.children.push(popped);
                } else {
                    out.symbols.push(popped);
                }
            } else {
                break;
            }
        }
        i += 1;
    }

    while let Some((_, popped)) = container_stack.pop() {
        if let Some((_, parent)) = container_stack.last_mut() {
            parent.children.push(popped);
        } else {
            out.symbols.push(popped);
        }
    }
}

struct ParsedDecl {
    symbol: Symbol,
    is_container: bool,
    end_line: usize,
}

fn is_import_line(trimmed: &str, is_ts: bool) -> bool {
    trimmed.starts_with("import ")
        || trimmed.starts_with("import{")
        || trimmed.starts_with("#include ")
        || trimmed.starts_with("using ")
        || trimmed.starts_with("package ")
        || (is_ts && trimmed.starts_with("export ") && trimmed.contains(" from "))
}

fn parse_c_or_ts_declaration(
    lines: &[&str],
    start: usize,
    is_ts: bool,
    in_container: bool,
    doc: Option<String>,
) -> Option<ParsedDecl> {
    let first = lines[start].trim();
    if first.starts_with('@')
        || first.starts_with("return ")
        || first.starts_with("if ")
        || first.starts_with("for ")
        || first.starts_with("while ")
        || first.starts_with("switch ")
    {
        return None;
    }

    // Collect multi-line signature header until `{`, `=>`, or `;` (max 6 lines)
    let mut header = String::new();
    let mut end_line = start;
    for (idx, line) in lines
        .iter()
        .enumerate()
        .take(lines.len().min(start + 6))
        .skip(start)
    {
        let l = line.trim();
        if !header.is_empty() {
            header.push(' ');
        }
        header.push_str(l);
        end_line = idx;
        if l.contains('{') || l.contains(';') || l.contains("=>") {
            break;
        }
    }

    let trimmed = header.trim();
    let vis = if trimmed.starts_with("private ") || trimmed.starts_with("protected ") {
        Visibility::Private
    } else if trimmed.starts_with("export ")
        || trimmed.starts_with("public ")
        || trimmed.starts_with("pub ")
        || (!is_ts && !in_container && !trimmed.starts_with("static "))
    {
        Visibility::Public
    } else {
        Visibility::Private
    };

    // Strip leading modifiers to inspect keyword
    let mut rest = trimmed;
    loop {
        let mut matched = false;
        for m in [
            "export ",
            "default ",
            "declare ",
            "abstract ",
            "async ",
            "public ",
            "private ",
            "protected ",
            "internal ",
            "static ",
            "final ",
            "override ",
            "virtual ",
            "readonly ",
            "extern ",
            "inline ",
            "const ",
            "let ",
            "var ",
        ] {
            if let Some(next) = rest.strip_prefix(m) {
                rest = next.trim_start();
                matched = true;
                break;
            }
        }
        if !matched {
            break;
        }
    }

    let (kind, is_container) = if rest.starts_with("interface ") {
        (SymbolKind::Interface, true)
    } else if rest.starts_with("class ") {
        (SymbolKind::Class, true)
    } else if rest.starts_with("struct ") {
        (SymbolKind::Struct, true)
    } else if rest.starts_with("enum ") {
        (SymbolKind::Enum, false)
    } else if rest.starts_with("type ") && is_ts {
        (SymbolKind::Type, false)
    } else if rest.starts_with("function ")
        || rest.starts_with("func ")
        || rest.starts_with("fn ")
        || rest.starts_with("fun ")
    {
        (
            if in_container {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            },
            false,
        )
    } else if is_ts && trimmed.contains("=>") && trimmed.contains('(') {
        (SymbolKind::Function, false)
    } else if !trimmed.starts_with("type ") && looks_like_typed_signature(trimmed, in_container) {
        (
            if in_container {
                SymbolKind::Method
            } else {
                SymbolKind::Function
            },
            false,
        )
    } else if is_ts
        && trimmed.starts_with("export ")
        && (trimmed.contains("const ") || trimmed.contains("let "))
    {
        (SymbolKind::Const, false)
    } else {
        return None;
    };

    // Strip body / value literals cleanly
    let sig_raw = if kind == SymbolKind::Const {
        // Keep only before `=` so secrets don't leak!
        trimmed.split('=').next().unwrap_or(trimmed).trim()
    } else if kind == SymbolKind::Type {
        // Type aliases contain type shape, not runtime values; keep bounded
        trimmed.trim_end_matches(';').trim()
    } else if let Some(idx) = find_body_start(trimmed) {
        trimmed[..idx].trim()
    } else {
        trimmed.trim_end_matches(';').trim()
    };

    if sig_raw.is_empty() {
        return None;
    }

    let name = extract_decl_name(sig_raw, kind);
    Some(ParsedDecl {
        symbol: Symbol {
            kind,
            name,
            signature: truncate_clean(sig_raw, MAX_SIGNATURE_LEN),
            doc,
            visibility: vis,
            line: start as u32 + 1,
            children: Vec::new(),
        },
        is_container,
        end_line,
    })
}

fn looks_like_typed_signature(trimmed: &str, in_container: bool) -> bool {
    let before_brace = trimmed.split('{').next().unwrap_or(trimmed).trim();
    if !before_brace.contains('(') || !before_brace.contains(')') {
        return false;
    }
    let before_paren = before_brace.split('(').next().unwrap_or("").trim();
    if before_paren.is_empty() || before_paren.contains('=') || before_paren.contains('.') {
        return false;
    }
    let words: Vec<&str> = before_paren.split_whitespace().collect();
    if in_container {
        !words.is_empty()
    } else {
        words.len() >= 2 && (trimmed.contains('{') || trimmed.ends_with(';'))
    }
}

fn find_body_start(s: &str) -> Option<usize> {
    if let Some(brace) = s.find('{') {
        return Some(brace);
    }
    // For expression-bodied arrow functions (`const f: (a: T) => U = (a) => a + 1`),
    // locate `=>` after the assignment `=`, or the last `=>`.
    s.rfind("=>")
}

fn extract_decl_name(sig: &str, kind: SymbolKind) -> String {
    match kind {
        SymbolKind::Interface
        | SymbolKind::Class
        | SymbolKind::Struct
        | SymbolKind::Enum
        | SymbolKind::Type => {
            for kw in ["interface ", "class ", "struct ", "enum ", "type "] {
                if let Some(pos) = sig.find(kw) {
                    let after = &sig[pos + kw.len()..];
                    return after
                        .split(|c: char| !c.is_alphanumeric() && c != '_')
                        .find(|t| !t.is_empty())
                        .unwrap_or("")
                        .to_string();
                }
            }
            String::new()
        }
        SymbolKind::Function | SymbolKind::Method => {
            let head = sig.split('(').next().unwrap_or(sig);
            let head = head.split('<').next().unwrap_or(head);
            head.split(|c: char| !c.is_alphanumeric() && c != '_')
                .rfind(|t| !t.is_empty())
                .unwrap_or("")
                .to_string()
        }
        SymbolKind::Const => sig
            .split_whitespace()
            .last()
            .unwrap_or("")
            .trim_end_matches(':')
            .to_string(),
        _ => String::new(),
    }
}

fn extract_script_fallback(lines: &[&str], with_docs: bool, out: &mut ExtractedFile) {
    let mut pending_doc: Option<String> = None;
    for (idx, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if trimmed.starts_with('#') {
            if with_docs && !trimmed.starts_with("#!") {
                let cleaned = trimmed.trim_start_matches('#').trim();
                if !cleaned.is_empty() && pending_doc.is_none() {
                    pending_doc = Some(truncate_clean(cleaned, MAX_DOC_LEN));
                }
            }
            continue;
        }
        if trimmed.is_empty() {
            pending_doc = None;
            continue;
        }
        if trimmed.starts_with("require ")
            || trimmed.starts_with("require_relative ")
            || trimmed.starts_with("source ")
            || trimmed.starts_with("Import-Module ")
        {
            out.dependencies.push(truncate_clean(trimmed, MAX_DEP_LEN));
            pending_doc = None;
            continue;
        }
        if trimmed.starts_with("def ")
            || trimmed.starts_with("class ")
            || trimmed.starts_with("module ")
            || trimmed.starts_with("function ")
            || trimmed.starts_with("local function ")
        {
            let sig = trimmed.split('{').next().unwrap_or(trimmed).trim();
            let kind = if trimmed.starts_with("class ") || trimmed.starts_with("module ") {
                SymbolKind::Class
            } else {
                SymbolKind::Function
            };
            let name = extract_decl_name(sig, kind);
            out.symbols.push(Symbol {
                kind,
                name,
                signature: truncate_clean(sig, MAX_SIGNATURE_LEN),
                doc: pending_doc.take(),
                visibility: Visibility::Public,
                line: idx as u32 + 1,
                children: Vec::new(),
            });
            continue;
        }
        pending_doc = None;
    }
}

fn leading_close_braces(s: &str) -> usize {
    s.bytes().take_while(|&b| b == b'}').count()
}

fn update_brace_depth(mut depth: usize, line: &str) -> usize {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            break;
        }
        if b == b'"' || b == b'\'' || b == b'`' {
            in_quote = Some(b);
        } else if b == b'{' {
            depth += 1;
        } else if b == b'}' {
            depth = depth.saturating_sub(1);
        }
        i += 1;
    }
    depth
}

fn child_text(node: Node<'_>, field: &str, bytes: &[u8]) -> Option<String> {
    let child = node.child_by_field_name(field)?;
    slice_clean(bytes, child.start_byte(), child.end_byte(), 120)
}

fn slice_raw(bytes: &[u8], start: usize, end: usize) -> Cow<'_, str> {
    let end = end.min(bytes.len());
    let start = start.min(end);
    String::from_utf8_lossy(&bytes[start..end])
}

fn slice_clean(bytes: &[u8], start: usize, end: usize, max_len: usize) -> Option<String> {
    let raw = slice_raw(bytes, start, end);
    let cleaned = truncate_clean(&raw, max_len);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

/// Strip single-line `//` comments (outside string literals) before collapsing onto one line
/// so an internal comment inside a struct/enum body never comments out subsequent fields.
fn slice_without_line_comments(
    bytes: &[u8],
    start: usize,
    end: usize,
    max_len: usize,
) -> Option<String> {
    let raw = slice_raw(bytes, start, end);
    let mut stripped = String::with_capacity(raw.len());
    for line in raw.lines() {
        stripped.push_str(strip_line_comment(line));
        stripped.push(' ');
    }
    let cleaned = truncate_clean(&stripped, max_len);
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned)
    }
}

fn strip_line_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut i = 0;
    let mut in_quote: Option<u8> = None;
    while i < bytes.len() {
        let b = bytes[i];
        if let Some(q) = in_quote {
            if b == b'\\' {
                i += 2;
                continue;
            }
            if b == q {
                in_quote = None;
            }
            i += 1;
            continue;
        }
        if b == b'"' {
            in_quote = Some(b);
        } else if b == b'/' && i + 1 < bytes.len() && bytes[i + 1] == b'/' {
            return &line[..i];
        }
        i += 1;
    }
    line
}

/// Collapse internal newlines/runs of whitespace and cap length safely on char boundaries.
pub fn truncate_clean(input: &str, max_len: usize) -> String {
    let mut collapsed = String::with_capacity(input.len().min(max_len + 8));
    let mut prev_ws = false;
    for ch in input.trim().chars() {
        if ch.is_whitespace() {
            if !prev_ws {
                collapsed.push(' ');
                prev_ws = true;
            }
        } else {
            collapsed.push(ch);
            prev_ws = false;
        }
        if collapsed.len() > max_len + 16 {
            break;
        }
    }

    let trimmed = collapsed.trim();
    if trimmed.chars().count() <= max_len {
        return trimmed.to_string();
    }
    let mut out: String = trimmed.chars().take(max_len.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn rust_visibility(sig: &str) -> Visibility {
    let s = sig.trim_start();
    if s.starts_with("pub(") {
        Visibility::Crate
    } else if s.starts_with("pub ") {
        Visibility::Public
    } else {
        Visibility::Private
    }
}

fn go_visibility(name: &str) -> Visibility {
    match name.chars().next() {
        Some(c) if c.is_uppercase() => Visibility::Public,
        _ => Visibility::Private,
    }
}

fn extract_go_type_name(sig: &str) -> Option<String> {
    let rest = sig.strip_prefix("type ")?.trim_start();
    let name = rest
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()?;
    if name.is_empty() {
        None
    } else {
        Some(name.to_string())
    }
}

fn collect_preceding_doc(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let mut docs = Vec::new();
    let mut cur = node.prev_sibling();
    let mut expected_line = node.start_position().row;

    while let Some(prev) = cur {
        let kind = prev.kind();
        let prev_end_line = prev.end_position().row;
        if expected_line.saturating_sub(prev_end_line) > 1 {
            break;
        }
        if matches!(kind, "line_comment" | "block_comment" | "comment") {
            let txt = slice_raw(bytes, prev.start_byte(), prev.end_byte());
            let trimmed = txt.trim();
            if trimmed.starts_with("///") || trimmed.starts_with("/**") || trimmed.starts_with("//")
            {
                let cleaned = trimmed
                    .trim_start_matches("///")
                    .trim_start_matches("/**")
                    .trim_end_matches("*/")
                    .trim_start_matches("//")
                    .trim_start_matches('*')
                    .trim();
                if !cleaned.is_empty() {
                    docs.push(cleaned.to_string());
                }
            }
            expected_line = prev.start_position().row;
            cur = prev.prev_sibling();
        } else if kind == "attribute_item" {
            expected_line = prev.start_position().row;
            cur = prev.prev_sibling();
        } else {
            break;
        }
    }

    if docs.is_empty() {
        return None;
    }
    docs.reverse();
    Some(truncate_clean(&docs.join(" "), MAX_DOC_LEN))
}

fn python_body_docstring(node: Node<'_>, bytes: &[u8]) -> Option<String> {
    let body = node.child_by_field_name("body")?;
    let mut c = body.walk();
    let first = body.named_children(&mut c).next()?;
    if first.kind() != "expression_statement" {
        return None;
    }
    let mut fc = first.walk();
    let expr = first.named_children(&mut fc).next()?;
    if expr.kind() != "string" {
        return None;
    }
    let raw = slice_raw(bytes, expr.start_byte(), expr.end_byte());
    let cleaned = raw
        .trim()
        .trim_start_matches("\"\"\"")
        .trim_end_matches("\"\"\"")
        .trim_start_matches("'''")
        .trim_end_matches("'''")
        .trim_matches('"')
        .trim_matches('\'')
        .trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(truncate_clean(cleaned, MAX_DOC_LEN))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_export_never_leaks_function_body_or_secrets() {
        let code = r#"
import { helper } from './helper';
export const API_KEY = "sk-live-SUPER-SECRET-12345";
export function login(user, pass) {
    const secret = "internal-body-secret";
    return user === secret;
}
export { something } from './other';
"#;
        let res = extract_file(
            "src/auth.js",
            LanguageId::JavaScript,
            code.as_bytes(),
            false,
        );
        let joined = format!("{:?} {:?}", res.symbols, res.dependencies);
        assert!(
            !joined.contains("sk-live-SUPER-SECRET-12345"),
            "secret leaked: {joined}"
        );
        assert!(
            !joined.contains("internal-body-secret"),
            "body leaked: {joined}"
        );
        assert!(res.dependencies.iter().any(|d| d.contains("./helper")));
        assert!(res.dependencies.iter().any(|d| d.contains("./other")));
        assert!(
            res.symbols
                .iter()
                .any(|s| s.signature == "export function login(user, pass)")
        );
        assert!(
            res.symbols
                .iter()
                .any(|s| s.signature == "export const API_KEY")
        );
    }

    #[test]
    fn deeply_nested_ast_does_not_stack_overflow() {
        let depth = 600;
        let mut evil = String::new();
        for _ in 0..depth {
            evil.push_str("if (true) { ");
        }
        evil.push_str("const x = 1;");
        for _ in 0..depth {
            evil.push_str(" }");
        }

        let res = extract_file("evil.js", LanguageId::JavaScript, evil.as_bytes(), false);
        assert!(
            res.diagnostics
                .iter()
                .any(|d| d.message.contains("nesting exceeded"))
        );

        let mut arr = String::from("const y = ");
        arr.push_str(&"[".repeat(5_000));
        arr.push('1');
        arr.push_str(&"]".repeat(5_000));
        arr.push(';');
        let res2 = extract_file("arr.js", LanguageId::JavaScript, arr.as_bytes(), false);
        assert!(res2.diagnostics.is_empty());
    }

    #[test]
    fn typescript_extracts_interfaces_types_and_strips_bodies() {
        let ts = r#"
import { Request } from './http';
/** User record */
export interface User {
    id: string;
    email: string;
}
export type Role = 'admin' | 'user';
export class AuthService {
    async login(req: Request): Promise<User> {
        const secret = "never-leak";
        return { id: "1", email: "a@b.c" };
    }
}
"#;
        let res = extract_file("src/auth.ts", LanguageId::TypeScript, ts.as_bytes(), true);
        let joined = format!("{:?}", res.symbols);
        assert!(!joined.contains("never-leak"));
        assert!(
            res.symbols
                .iter()
                .any(|s| s.kind == SymbolKind::Interface && s.name == "User")
        );
        assert!(
            res.symbols
                .iter()
                .any(|s| s.kind == SymbolKind::Type && s.name == "Role")
        );
        let cls = res
            .symbols
            .iter()
            .find(|s| s.kind == SymbolKind::Class && s.name == "AuthService")
            .unwrap();
        assert!(cls.children.iter().any(|m| m.name == "login"));
    }

    #[test]
    fn typescript_multiline_import_and_typed_arrow_do_not_break_extraction() {
        let ts = r#"
import {
    Request,
    Response,
} from './http';

export const transform: (x: number) => string = (x) => {
    return String(x);
};

export function handler(req: Request): Response {
    return {};
}
"#;
        let res = extract_file(
            "src/handler.ts",
            LanguageId::TypeScript,
            ts.as_bytes(),
            false,
        );
        assert!(
            res.symbols.iter().any(|s| s.name == "handler"),
            "symbols missing after multiline import: {:?}",
            res.symbols
        );
        let arrow = res.symbols.iter().find(|s| s.name == "transform").unwrap();
        assert!(
            arrow.signature.contains("(x: number) => string"),
            "arrow type annotation truncated: {}",
            arrow.signature
        );
    }

    #[test]
    fn rust_struct_strips_inline_comments_before_collapsing() {
        let rs = r#"
pub struct Config {
    // server port comment
    pub port: u16,
    pub host: String,
}
"#;
        let res = extract_file("src/config.rs", LanguageId::Rust, rs.as_bytes(), false);
        let st = res.symbols.iter().find(|s| s.name == "Config").unwrap();
        assert!(!st.signature.contains("//"));
        assert!(st.signature.contains("pub port: u16"));
        assert!(st.signature.contains("pub host: String"));
    }

    #[test]
    fn rust_extracts_hierarchy_docs_and_strips_const_values() {
        let rs = r#"
use crate::db::Pool;
/// User account
pub struct User { pub id: u64 }
pub const SECRET_TOKEN: &str = "super-secret-value";
impl User {
    /// Fetch by id
    pub fn fetch(pool: &Pool) -> Self { todo!() }
}
"#;
        let res = extract_file("src/user.rs", LanguageId::Rust, rs.as_bytes(), true);
        let joined = format!("{:?}", res.symbols);
        assert!(!joined.contains("super-secret-value"));
        let st = res
            .symbols
            .iter()
            .find(|s| s.name == "User" && s.kind == SymbolKind::Struct)
            .unwrap();
        assert_eq!(st.doc.as_deref(), Some("User account"));
        let imp = res
            .symbols
            .iter()
            .find(|s| s.kind == SymbolKind::Impl)
            .unwrap();
        assert_eq!(imp.children.len(), 1);
        assert_eq!(imp.children[0].name, "fetch");
        assert_eq!(imp.children[0].doc.as_deref(), Some("Fetch by id"));
    }
}
