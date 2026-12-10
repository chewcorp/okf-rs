//! CommonMark reading: links, footnote labels, top-level headings.

use pulldown_cmark::{Event, HeadingLevel, Options, Parser, Tag, TagEnd};

#[derive(Debug, Clone, PartialEq)]
pub struct Link {
    pub text: String,
    /// The destination as markdown-it normalizes it (percent-encoded).
    pub target: String,
    pub title: Option<String>,
}

/// Non-image links in document order.
pub fn links(markdown: &str) -> Vec<Link> {
    let mut out = Vec::new();
    let mut current: Option<Link> = None;
    let mut image_depth = 0;
    for event in Parser::new_ext(markdown, Options::empty()) {
        match event {
            Event::Start(Tag::Image { .. }) => image_depth += 1,
            Event::End(TagEnd::Image) => image_depth -= 1,
            Event::Start(Tag::Link {
                dest_url, title, ..
            }) if current.is_none() => {
                current = Some(Link {
                    text: String::new(),
                    target: normalize_link(&dest_url),
                    title: (!title.is_empty()).then(|| title.to_string()),
                });
            }
            Event::End(TagEnd::Link) => out.extend(current.take()),
            Event::Text(t) | Event::Code(t) if image_depth == 0 => {
                if let Some(link) = current.as_mut() {
                    link.text.push_str(&t);
                }
            }
            _ => {}
        }
    }
    out
}

/// Visible prose: inline text of paragraphs, headings and table cells, with
/// code spans and images as a space. Code blocks and raw HTML are dropped.
pub fn prose(markdown: &str) -> String {
    let mut out = String::new();
    let (mut code_block, mut image) = (0, 0);
    for event in Parser::new_ext(markdown, Options::empty()) {
        match event {
            Event::Start(Tag::CodeBlock(_)) => code_block += 1,
            Event::End(TagEnd::CodeBlock) => code_block -= 1,
            Event::Start(Tag::Image { .. }) => {
                image += 1;
                out.push(' ');
            }
            Event::End(TagEnd::Image) => image -= 1,
            Event::Text(t) if code_block == 0 && image == 0 => out.push_str(&t),
            Event::Code(_) if image == 0 => out.push(' '),
            Event::SoftBreak | Event::HardBreak if image == 0 => out.push('\n'),
            Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::TableCell | TagEnd::Item,
            ) => out.push('\n'),
            _ => {}
        }
    }
    out
}

/// `os.path.relpath(target, start)` for absolute paths, POSIX separators,
/// percent-encoded with `/` kept.
pub fn relative_href(target: &std::path::Path, start: &std::path::Path) -> String {
    let t: Vec<_> = target.components().collect();
    let s: Vec<_> = start.components().collect();
    let common = t.iter().zip(&s).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = vec!["..".into(); s.len() - common];
    parts.extend(
        t[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    let rel = parts.join("/");
    let mut out = String::new();
    for b in rel.bytes() {
        if b.is_ascii_alphanumeric() || b"/_.-~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// markdown-it `normalizeLink`: percent-encode everything outside mdurl's
/// safe set, keeping existing `%XX` escapes.
pub fn normalize_link(url: &str) -> String {
    const SAFE: &str = ";/?:@&=+$,-_.!~*'()#";
    let bytes = url.as_bytes();
    let mut out = String::with_capacity(url.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            out.push_str(&url[i..i + 3]);
            i += 3;
        } else if b.is_ascii_alphanumeric() || SAFE.as_bytes().contains(&b) {
            out.push(b as char);
            i += 1;
        } else {
            out.push_str(&format!("%{b:02X}"));
            i += 1;
        }
    }
    out
}

/// Percent-decode one path segment (Python `urllib.parse.unquote`).
pub fn unquote(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && bytes[i + 1].is_ascii_hexdigit()
            && bytes[i + 2].is_ascii_hexdigit()
        {
            out.push(u8::from_str_radix(&s[i + 1..i + 3], 16).unwrap_or(0));
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Escape text so CommonMark reads it back literally inside a line.
pub fn escape_inline(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for (i, c) in text.char_indices() {
        // `&` only needs escaping where it would start an entity reference.
        let entity = c == '&' && {
            let rest = &text[i + 1..];
            let name = rest
                .find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '#'))
                .unwrap_or(rest.len());
            name > 0 && rest[name..].starts_with(';')
        };
        // Intraword `_` cannot open emphasis, so it stays bare (`TIME_WAIT`).
        let intraword = c == '_'
            && text[..i]
                .chars()
                .next_back()
                .is_some_and(char::is_alphanumeric)
            && text[i + 1..]
                .chars()
                .next()
                .is_some_and(char::is_alphanumeric);
        if ("\\`*_[]<>!".contains(c) && !intraword) || entity {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `[text](dest)` with the destination quoted so it survives a re-parse.
pub fn render_link(text: &str, dest: &str) -> String {
    let dest = if dest.contains([' ', '(', ')', '<', '>']) {
        format!("<{}>", dest.replace('<', "%3C").replace('>', "%3E"))
    } else {
        dest.to_string()
    };
    format!("[{}]({dest})", escape_inline(text))
}

pub fn line_of(text: &str, offset: usize) -> usize {
    text[..offset.min(text.len())]
        .bytes()
        .filter(|&b| b == b'\n')
        .count()
        + 1
}

#[derive(Debug)]
pub struct Heading {
    pub level: u8,
    pub text: String,
    pub line: usize,
}

/// Headings that are direct children of the document (not in lists or quotes).
pub fn top_level_headings(markdown: &str) -> Vec<Heading> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut current: Option<Heading> = None;
    for (event, range) in Parser::new_ext(markdown, Options::empty()).into_offset_iter() {
        match event {
            Event::Start(Tag::Heading { level, .. }) if depth == 0 => {
                current = Some(Heading {
                    level: level_num(level),
                    text: String::new(),
                    line: line_of(markdown, range.start),
                });
            }
            Event::End(TagEnd::Heading(_)) if depth == 0 => {
                if let Some(mut h) = current.take() {
                    h.text = h.text.trim().to_string();
                    out.push(h);
                }
            }
            Event::Start(Tag::Heading { .. }) => {}
            Event::Start(_) => depth += 1,
            Event::End(TagEnd::Heading(_)) => {}
            Event::End(_) => depth = depth.saturating_sub(1),
            Event::Text(t) | Event::Code(t) => {
                if let Some(h) = current.as_mut() {
                    h.text.push_str(&t);
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some(h) = current.as_mut() {
                    h.text.push('\n');
                }
            }
            _ => {}
        }
    }
    out
}

fn level_num(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

#[derive(Debug, PartialEq)]
pub struct Footnote {
    pub label: String,
    pub line: usize,
    pub is_definition: bool,
}

fn footnote_label_ok(label: &str) -> bool {
    !label.is_empty()
        && label
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

/// `[^label]` references and `[^label]:` definitions outside code.
pub fn footnotes(body: &str) -> Vec<Footnote> {
    let mut out = Vec::new();
    let mut text_run: Option<(String, usize)> = None;
    let flush = |run: &mut Option<(String, usize)>, out: &mut Vec<Footnote>| {
        if let Some((text, start)) = run.take() {
            scan_footnote_text(&text, line_of(body, start), out);
        }
    };
    let mut link_text: Option<(String, usize)> = None;
    for (event, range) in Parser::new_ext(body, Options::ENABLE_FOOTNOTES).into_offset_iter() {
        match event {
            Event::Text(t) => {
                if let Some((lt, _)) = link_text.as_mut() {
                    lt.push_str(&t);
                }
                match text_run.as_mut() {
                    Some((s, _)) => s.push_str(&t),
                    None => text_run = Some((t.to_string(), range.start)),
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                if let Some((s, _)) = text_run.as_mut() {
                    s.push('\n');
                }
            }
            Event::FootnoteReference(label) => {
                flush(&mut text_run, &mut out);
                if footnote_label_ok(&label) {
                    out.push(Footnote {
                        label: label.to_string(),
                        line: line_of(body, range.start),
                        is_definition: false,
                    });
                }
            }
            Event::Start(Tag::FootnoteDefinition(label)) => {
                flush(&mut text_run, &mut out);
                if footnote_label_ok(&label) {
                    out.push(Footnote {
                        label: label.to_string(),
                        line: line_of(body, range.start),
                        is_definition: true,
                    });
                }
            }
            Event::Start(Tag::Link { .. }) => {
                flush(&mut text_run, &mut out);
                link_text = Some((String::new(), range.start));
            }
            Event::End(TagEnd::Link) => {
                flush(&mut text_run, &mut out);
                if let Some((t, start)) = link_text.take()
                    && let Some(label) = t.strip_prefix('^').filter(|l| footnote_label_ok(l))
                {
                    out.push(Footnote {
                        label: label.to_string(),
                        line: line_of(body, start),
                        is_definition: false,
                    });
                }
            }
            _ => flush(&mut text_run, &mut out),
        }
    }
    flush(&mut text_run, &mut out);
    out
}

fn scan_footnote_text(text: &str, first_line: usize, out: &mut Vec<Footnote>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while let Some(pos) = text[i..].find("[^") {
        let start = i + pos;
        let label_start = start + 2;
        let label_len = bytes[label_start..]
            .iter()
            .take_while(|b| b.is_ascii_alphanumeric() || **b == b'-')
            .count();
        let close = label_start + label_len;
        let boundary_ok = bytes
            .get(close + 1)
            .is_none_or(|b| !(b.is_ascii_alphanumeric() || *b == b'-'));
        if label_len > 0 && bytes.get(close) == Some(&b']') && boundary_ok {
            out.push(Footnote {
                label: text[label_start..close].to_string(),
                line: first_line + text[..start].matches('\n').count(),
                is_definition: bytes.get(close + 1) == Some(&b':'),
            });
            i = close + 1;
        } else {
            i = start + 2;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_links_like_markdown_it() {
        let l = links(
            "See [a *b*](<my file.md> \"T\") and ![img](x.md) and [r][1]\n\n[1]: <other note.md>\n",
        );
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].text, "a b");
        assert_eq!(l[0].title.as_deref(), Some("T"));
        assert_eq!(links("[x](<my file.md>)")[0].target, "my%20file.md");
        assert_eq!(l[1].target, "other%20note.md");
        assert!(links("`[x](y.md)`").is_empty());
    }

    #[test]
    fn prose_and_hrefs() {
        assert_eq!(
            prose("Hi `x` [a](b.md)\n\n```\ncode\n```\n\n- item ![alt](i.png)\n"),
            "Hi   a\nitem  \n"
        );
        let p = std::path::Path::new;
        assert_eq!(
            relative_href(p("/r/a/my note.md"), p("/r/b")),
            "../a/my%20note.md"
        );
        assert_eq!(
            escape_inline("TIME_WAIT & A&amp; _x_"),
            "TIME_WAIT & A\\&amp; \\_x\\_"
        );
    }

    #[test]
    fn normalizes_and_unquotes() {
        assert_eq!(normalize_link("café.md"), "caf%C3%A9.md");
        assert_eq!(normalize_link("a%20b.md"), "a%20b.md");
        assert_eq!(unquote("a%20b%C3%A9"), "a bé");
        assert_eq!(unquote("100%"), "100%");
    }

    #[test]
    fn rendered_links_round_trip() {
        let r = render_link("A [b] *c*", "dir/my (x).md");
        let l = links(&r);
        assert_eq!(l[0].text, "A [b] *c*");
        assert_eq!(unquote(&l[0].target), "dir/my (x).md");
    }

    #[test]
    fn finds_footnotes() {
        let f = footnotes("Claim.[^a-1] and `[^code]`\n\n[^a-1]: Source\n\nBad [^x]y\n");
        let labels: Vec<_> = f
            .iter()
            .map(|f| (f.label.as_str(), f.is_definition))
            .collect();
        assert_eq!(labels, vec![("a-1", false), ("a-1", true)]);
    }

    #[test]
    fn top_level_headings_skip_nested() {
        let h = top_level_headings("# T\n\n## 2026-01-02\n\n- ## nested\n\n> ## quoted\n");
        let texts: Vec<_> = h
            .iter()
            .map(|h| (h.level, h.text.as_str(), h.line))
            .collect();
        assert_eq!(texts, vec![(1, "T", 1), (2, "2026-01-02", 3)]);
    }
}
