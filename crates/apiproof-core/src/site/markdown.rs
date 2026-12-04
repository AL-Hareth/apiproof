//! A small Markdown subset for descriptions (docs/SPEC.md §15.3), written
//! in-house: headings, paragraphs, `-` and `1.` lists, fenced code, inline
//! code, `**bold**`, `*emphasis*` and `[links](url)`.
//!
//! Safe by construction: all text is HTML-escaped, raw HTML is shown as
//! text, and a link is only made for `http:`, `https:`, `mailto:`, `#` and
//! relative targets. Anything else renders as plain text.

/// The kind of block being collected.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    None,
    Paragraph,
    BulletList,
    NumberedList,
}

/// Renders a description as HTML.
pub fn render(markdown: &str) -> String {
    let mut renderer = Renderer::default();
    let mut lines = markdown.lines();
    while let Some(line) = lines.next() {
        match line.trim_start().strip_prefix("```") {
            Some(_) => renderer.code_block(&mut lines),
            None => renderer.line(line),
        }
    }
    renderer.close_block();
    renderer.out
}

/// Collects lines into blocks and writes their HTML.
#[derive(Debug, Default)]
struct Renderer {
    out: String,
    /// Text of the paragraph being collected.
    paragraph: Vec<String>,
    block: Option<Block>,
}

impl Renderer {
    /// The block currently open.
    fn current(&self) -> Block {
        self.block.unwrap_or(Block::None)
    }

    /// Handles one line outside a code block.
    fn line(&mut self, line: &str) {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            self.close_block();
            return;
        }
        if let Some((level, text)) = heading(trimmed) {
            self.close_block();
            let tag = heading_tag(level);
            self.out
                .push_str(&format!("<{tag}>{}</{tag}>\n", render_inline(text)));
            return;
        }
        if let Some(text) = bullet_item(trimmed) {
            self.list_item(Block::BulletList, text);
            return;
        }
        if let Some(text) = numbered_item(trimmed) {
            self.list_item(Block::NumberedList, text);
            return;
        }
        if self.current() != Block::Paragraph {
            self.close_block();
            self.block = Some(Block::Paragraph);
        }
        self.paragraph.push(trimmed.to_string());
    }

    /// Adds a list item, opening the list if needed.
    fn list_item(&mut self, kind: Block, text: &str) {
        if self.current() != kind {
            self.close_block();
            self.out.push_str(list_open_tag(kind));
            self.block = Some(kind);
        }
        self.out
            .push_str(&format!("<li>{}</li>\n", render_inline(text)));
    }

    /// Copies lines up to the closing fence into `<pre><code>`, escaped.
    fn code_block<'a>(&mut self, lines: &mut impl Iterator<Item = &'a str>) {
        self.close_block();
        let mut code = String::new();
        for line in lines.by_ref() {
            if line.trim_start().starts_with("```") {
                break;
            }
            code.push_str(line);
            code.push('\n');
        }
        self.out
            .push_str(&format!("<pre><code>{}</code></pre>\n", escape_html(&code)));
    }

    /// Writes out and closes whatever block is open.
    fn close_block(&mut self) {
        match self.current() {
            Block::None => {}
            Block::Paragraph => {
                let text = self.paragraph.join("\n");
                self.out
                    .push_str(&format!("<p>{}</p>\n", render_inline(&text)));
                self.paragraph.clear();
            }
            Block::BulletList => self.out.push_str("</ul>\n"),
            Block::NumberedList => self.out.push_str("</ol>\n"),
        }
        self.block = None;
    }
}

/// `## Title` → `(2, "Title")`. Needs a space after the `#`s.
fn heading(line: &str) -> Option<(usize, &str)> {
    let level = line.chars().take_while(|c| *c == '#').count();
    if level == 0 || level > 6 {
        return None;
    }
    let text = line[level..].strip_prefix(' ')?;
    Some((level, text.trim()))
}

/// Description headings sit under the page's own title, so `#` becomes
/// `<h3>` and so on, down to `<h6>`.
fn heading_tag(level: usize) -> String {
    format!("h{}", (level + 2).min(6))
}

/// `- item`, `* item` or `+ item` → `item`.
fn bullet_item(line: &str) -> Option<&str> {
    for marker in ["- ", "* ", "+ "] {
        if let Some(text) = line.strip_prefix(marker) {
            return Some(text);
        }
    }
    None
}

/// `12. item` → `item`.
fn numbered_item(line: &str) -> Option<&str> {
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    line[digits..].strip_prefix(". ")
}

fn list_open_tag(kind: Block) -> &'static str {
    match kind {
        Block::NumberedList => "<ol>\n",
        _ => "<ul>\n",
    }
}

/// Renders inline Markdown: code spans, links, bold and emphasis.
pub fn render_inline(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let consumed = match first {
            '`' => code_span(rest, &mut out),
            '[' => link(rest, &mut out),
            '*' => emphasis(rest, &mut out),
            _ => None,
        };
        match consumed {
            Some(length) => rest = &rest[length..],
            None => {
                out.push_str(&escape_html(&rest[..first.len_utf8()]));
                rest = &rest[first.len_utf8()..];
            }
        }
    }
    out
}

/// `` `code` `` → `<code>code</code>`. Returns the bytes consumed.
fn code_span(text: &str, out: &mut String) -> Option<usize> {
    let close = text[1..].find('`')? + 1;
    out.push_str("<code>");
    out.push_str(&escape_html(&text[1..close]));
    out.push_str("</code>");
    Some(close + 1)
}

/// `**bold**` or `*emphasis*`. Returns the bytes consumed.
fn emphasis(text: &str, out: &mut String) -> Option<usize> {
    let (marker, tag) = if text.starts_with("**") {
        ("**", "strong")
    } else {
        ("*", "em")
    };
    let inner_start = marker.len();
    let inner_length = text[inner_start..].find(marker)?;
    if inner_length == 0 {
        return None;
    }
    let inner = &text[inner_start..inner_start + inner_length];
    if !hugs_its_markers(inner) {
        return None;
    }
    out.push_str(&format!("<{tag}>{}</{tag}>", render_inline(inner)));
    Some(inner_start + inner_length + marker.len())
}

/// True when emphasized text starts and ends with a non-space character,
/// so `2 * 3 * 4` stays plain while `*fast*` is emphasis.
fn hugs_its_markers(inner: &str) -> bool {
    let starts_with_space = inner.starts_with(char::is_whitespace);
    let ends_with_space = inner.ends_with(char::is_whitespace);
    !starts_with_space && !ends_with_space
}

/// `[text](url)`. An unsafe URL keeps the text and drops the link.
/// Returns the bytes consumed.
fn link(text: &str, out: &mut String) -> Option<usize> {
    let label_end = text.find("](")?;
    let url_start = label_end + 2;
    let url_length = url_length(&text[url_start..])?;
    let label = &text[1..label_end];
    let url = text[url_start..url_start + url_length].trim();
    if is_safe_url(url) {
        out.push_str(&format!(
            "<a href=\"{}\">{}</a>",
            escape_html(url),
            render_inline(label)
        ));
    } else {
        out.push_str(&render_inline(label));
    }
    Some(url_start + url_length + 1)
}

/// The length of a link target up to its closing `)`. Parentheses inside
/// the target must balance, as in `wiki/Rust_(programming_language)`.
fn url_length(text: &str) -> Option<usize> {
    let mut depth = 0;
    for (position, character) in text.char_indices() {
        match character {
            '(' => depth += 1,
            ')' if depth == 0 => return Some(position),
            ')' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// `http:`, `https:`, `mailto:`, `#…`, or a relative path with no scheme.
fn is_safe_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    for prefix in ["http://", "https://", "mailto:", "#"] {
        if lower.starts_with(prefix) {
            return true;
        }
    }
    let before_path = lower.split(['/', '?', '#']).next().unwrap_or("");
    !url.is_empty() && !before_path.contains(':')
}

/// Escapes `&`, `<`, `>`, `"` and `'` for HTML text and attributes.
pub fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for character in text.chars() {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraphs_and_headings() {
        assert_eq!(
            render("# Users\n\nCreates a user.\nNeeds a token.\n\n### Notes"),
            "<h3>Users</h3>\n<p>Creates a user.\nNeeds a token.</p>\n<h5>Notes</h5>\n"
        );
        assert_eq!(render("#hashtag"), "<p>#hashtag</p>\n");
    }

    #[test]
    fn lists() {
        assert_eq!(
            render("Steps:\n1. log in\n2. create\n\n- a\n* b"),
            "<p>Steps:</p>\n<ol>\n<li>log in</li>\n<li>create</li>\n</ol>\n<ul>\n<li>a</li>\n<li>b</li>\n</ul>\n"
        );
    }

    #[test]
    fn fenced_code_is_escaped_and_kept_verbatim() {
        assert_eq!(
            render("```json\n{\"a\": \"<b>\"}\n  **not bold**\n```\nafter"),
            "<pre><code>{&quot;a&quot;: &quot;&lt;b&gt;&quot;}\n  **not bold**\n</code></pre>\n<p>after</p>\n"
        );
    }

    #[test]
    fn inline_markup() {
        assert_eq!(
            render_inline("**Bold** and *em* with `a<b>` and [docs](https://x.dev/a?b=1&c=2)"),
            "<strong>Bold</strong> and <em>em</em> with <code>a&lt;b&gt;</code> and \
             <a href=\"https://x.dev/a?b=1&amp;c=2\">docs</a>"
        );
        assert_eq!(render_inline("2 * 3 = 6"), "2 * 3 = 6");
        assert_eq!(render_inline("2 * 3 * 4"), "2 * 3 * 4");
        assert_eq!(render_inline("** spaced **"), "** spaced **");
        assert_eq!(render_inline("a *b* c"), "a <em>b</em> c");
        assert_eq!(render_inline("**"), "**");
        assert_eq!(render_inline("[not a link]"), "[not a link]");
    }

    #[test]
    fn link_targets_may_hold_balanced_parentheses() {
        assert_eq!(
            render_inline("[Rust](https://en.wikipedia.org/wiki/Rust_(language)) end"),
            "<a href=\"https://en.wikipedia.org/wiki/Rust_(language)\">Rust</a> end"
        );
        assert_eq!(
            render_inline("[open](https://x.dev/a(b)"),
            "[open](https://x.dev/a(b)"
        );
    }

    #[test]
    fn raw_html_is_shown_as_text() {
        assert_eq!(
            render("<script>alert(1)</script>"),
            "<p>&lt;script&gt;alert(1)&lt;/script&gt;</p>\n"
        );
        assert_eq!(
            render_inline("<img src=x onerror=alert(1)>"),
            "&lt;img src=x onerror=alert(1)&gt;"
        );
    }

    #[test]
    fn unsafe_links_lose_their_target() {
        assert_eq!(render_inline("[x](javascript:alert(1))"), "x");
        assert_eq!(render_inline("[x](JavaScript:alert)"), "x");
        assert_eq!(render_inline("[x](data:text/html,hi)"), "x");
        assert_eq!(
            render_inline("[x](\" onmouseover=\"alert)"),
            "<a href=\"&quot; onmouseover=&quot;alert\">x</a>"
        );
        assert_eq!(
            render_inline("[rel](../users.md#get) [mail](mailto:a@b.c) [top](#top)"),
            "<a href=\"../users.md#get\">rel</a> <a href=\"mailto:a@b.c\">mail</a> \
             <a href=\"#top\">top</a>"
        );
    }
}
