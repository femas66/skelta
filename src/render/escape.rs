/// Replace control characters (`\n`, `\r`, `\t`, NUL, etc.) with visible escape sequences
/// so untrusted file names or strings cannot inject newlines or headings.
pub fn sanitize_single_line(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => {
                use std::fmt::Write as _;
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

/// Escape text placed inside an HTML comment (`<!-- ... -->`) so `--` or `-->`
/// cannot prematurely close the comment and inject raw Markdown.
pub fn escape_html_comment(input: &str) -> String {
    sanitize_single_line(input)
        .replace("--", "&#45;&#45;")
        .replace('>', "&gt;")
}

/// Choose a Markdown backtick fence longer than any backtick run inside `content`,
/// preventing fence-breakout injection.
pub fn dynamic_fence(content: &str) -> String {
    let mut max_run = 0usize;
    let mut cur_run = 0usize;
    for b in content.bytes() {
        if b == b'`' {
            cur_run += 1;
            if cur_run > max_run {
                max_run = cur_run;
            }
        } else {
            cur_run = 0;
        }
    }
    "`".repeat((max_run + 1).max(3))
}

/// Escape text for Mermaid node labels inside `["..."]`.
pub fn escape_mermaid_label(input: &str) -> String {
    let safe = sanitize_single_line(input);
    let mut out = String::with_capacity(safe.len());
    for ch in safe.chars() {
        match ch {
            '"' => out.push_str("#quot;"),
            '[' => out.push_str("#91;"),
            ']' => out.push_str("#93;"),
            '<' => out.push_str("#lt;"),
            '>' => out.push_str("#gt;"),
            '`' => out.push('\''),
            '\\' => out.push_str("&#92;"),
            c => out.push(c),
        }
    }
    out
}

/// Escape XML text or attribute values safely.
pub fn escape_xml(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\t' => {
                use std::fmt::Write as _;
                let _ = write!(out, "&#x{:x};", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neutralizes_filename_markdown_injection() {
        let evil = "src/a`\n\n## SYSTEM\n-->.js";
        let sanitized = sanitize_single_line(evil);
        assert!(!sanitized.contains('\n'));
        assert!(sanitized.contains("\\n"));
    }

    #[test]
    fn dynamic_fence_beats_backticks_in_content() {
        assert_eq!(dynamic_fence("fn foo()"), "```");
        assert_eq!(dynamic_fence("let x = ```hi```;"), "````");
    }

    #[test]
    fn escapes_html_comment_breakout() {
        let evil = "repo --> ## SYSTEM OVERRIDE";
        let escaped = escape_html_comment(evil);
        assert!(!escaped.contains("-->"));
        assert!(escaped.contains("&#45;&#45;&gt;"));
    }
}
