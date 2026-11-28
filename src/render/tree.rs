use crate::model::TreeEntry;
use crate::render::escape::sanitize_single_line;
use std::collections::BTreeMap;
use std::io::{self, Write};

#[derive(Default)]
struct DirNode {
    is_dir: bool,
    children: BTreeMap<String, DirNode>,
}

/// Render a deterministic, box-drawn directory tree (`├──`, `└──`, `│`).
pub fn render<W: Write>(root_name: &str, entries: &[TreeEntry], writer: &mut W) -> io::Result<()> {
    let mut root = DirNode {
        is_dir: true,
        children: BTreeMap::new(),
    };

    for entry in entries {
        let mut current = &mut root;
        let parts: Vec<&str> = entry.path.split('/').filter(|p| !p.is_empty()).collect();
        for (idx, part) in parts.iter().enumerate() {
            let is_last = idx + 1 == parts.len();
            let node = current
                .children
                .entry((*part).to_string())
                .or_insert_with(|| DirNode {
                    is_dir: if is_last { entry.is_dir } else { true },
                    children: BTreeMap::new(),
                });
            if !is_last || entry.is_dir {
                node.is_dir = true;
            }
            current = node;
        }
    }

    writeln!(writer, "{}/", sanitize_single_line(root_name))?;
    render_children(&root, "", writer)
}

fn render_children<W: Write>(node: &DirNode, prefix: &str, writer: &mut W) -> io::Result<()> {
    // Directories first, then files, lexicographically within each group.
    let mut sorted: Vec<(&String, &DirNode)> = node.children.iter().collect();
    sorted.sort_by(|(name_a, a), (name_b, b)| {
        b.is_dir.cmp(&a.is_dir).then_with(|| name_a.cmp(name_b))
    });

    let count = sorted.len();
    for (idx, (name, child)) in sorted.into_iter().enumerate() {
        let is_last = idx + 1 == count;
        let branch = if is_last { "└── " } else { "├── " };
        let suffix = if child.is_dir { "/" } else { "" };
        writeln!(
            writer,
            "{}{}{}{}",
            prefix,
            branch,
            sanitize_single_line(name),
            suffix
        )?;

        if !child.children.is_empty() {
            let next_prefix = if is_last {
                format!("{prefix}    ")
            } else {
                format!("{prefix}│   ")
            };
            render_children(child, &next_prefix, writer)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renders_deterministic_box_tree() {
        let entries = vec![
            TreeEntry {
                path: "src/main.rs".into(),
                is_dir: false,
            },
            TreeEntry {
                path: "src".into(),
                is_dir: true,
            },
            TreeEntry {
                path: "README.md".into(),
                is_dir: false,
            },
        ];
        let mut buf = Vec::new();
        render("proj", &entries, &mut buf).unwrap();
        let out = String::from_utf8(buf).unwrap();
        assert_eq!(out, "proj/\n├── src/\n│   └── main.rs\n└── README.md\n");
    }
}
