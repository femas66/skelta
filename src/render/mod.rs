pub mod escape;
pub mod json;
pub mod markdown;
pub mod tree;
pub mod xml;

use crate::cli::Format;
use crate::model::Blueprint;
use std::io::{self, Write};

/// Options controlling output rendering.
#[derive(Debug, Clone, Copy)]
pub struct RenderOptions {
    pub line_numbers: bool,
}

/// Render a [`Blueprint`] in the requested format into `writer`.
pub fn render_blueprint<W: Write>(
    blueprint: &Blueprint,
    format: Format,
    opts: RenderOptions,
    writer: &mut W,
) -> io::Result<()> {
    match format {
        Format::AgentMd => markdown::render(blueprint, opts, writer),
        Format::AgentJson => json::render(blueprint, writer),
        Format::AgentXml => xml::render(blueprint, opts, writer),
        Format::TreeOnly => tree::render(&blueprint.root_name, &blueprint.tree_entries, writer),
    }
}
