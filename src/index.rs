//! `index.md`: generation from the manifest, parsing, and drift findings.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};

use serde_json::{Value, json};

use crate::config::{Bundle, Config};
use crate::doc::{self, repr_str};
use crate::md::{self, line_of};
use crate::paths::{display, rel_posix};
use crate::scan::{Entry, Manifest};
use crate::validate::Finding;

#[derive(Debug, Clone, PartialEq)]
pub struct IndexEntry {
    pub title: String,
    pub link: String,
    pub description: Option<String>,
}

#[derive(Debug, Default)]
pub struct ParsedIndex {
    /// (heading, entries) in document order.
    pub sections: Vec<(String, Vec<IndexEntry>)>,
    /// (heading, line, message) for malformed list items.
    pub problems: Vec<(String, usize, String)>,
}

pub struct Generated {
    pub body: String,
    pub problems: Vec<(String, PathBuf, String)>,
}

/// The bundle root plus every directory between it and a concept.
pub fn concept_directories(manifest: &Manifest, root: &Path) -> BTreeSet<PathBuf> {
    let mut dirs = BTreeSet::from([root.to_path_buf()]);
    for e in &manifest.concepts {
        let mut cur = e.path.parent();
        while let Some(d) = cur.filter(|d| d.starts_with(root) && *d != root) {
            dirs.insert(d.to_path_buf());
            cur = d.parent();
        }
    }
    dirs
}

/// Concepts directly in `dir`, and child directories holding concepts at any depth.
pub fn entries_for_directory<'a>(
    dir: &Path,
    manifest: &'a Manifest,
) -> (Vec<&'a Entry>, Vec<PathBuf>) {
    let mut direct = Vec::new();
    let mut subdirs = BTreeSet::new();
    for e in &manifest.concepts {
        let Ok(rel) = e.path.strip_prefix(dir) else {
            continue;
        };
        let mut parts = rel.components();
        let first = parts.next();
        if parts.next().is_none() {
            direct.push(e);
        } else if let Some(first) = first {
            subdirs.insert(dir.join(first));
        }
    }
    (direct, subdirs.into_iter().collect())
}

/// Upper-case each letter that follows a non-letter, lower-case the rest.
fn title_case(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_cased = false;
    for c in s.chars() {
        if prev_cased {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        prev_cased = c.is_alphabetic();
    }
    out
}

/// Whitespace runs render as one space, so an entry stays on one line.
fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn render_entry(e: &IndexEntry) -> String {
    let mut line = format!("* {}", md::render_link(&collapse(&e.title), &e.link));
    if let Some(d) = &e.description {
        line.push_str(" - ");
        line.push_str(&md::escape_inline(&collapse(d)));
    }
    line
}

pub fn generate(
    dir: &Path,
    entries: &[&Entry],
    subdirs: &[PathBuf],
    metadata_file: &str,
    validate_meta: &dyn Fn(&doc::Frontmatter) -> Vec<Finding>,
) -> Generated {
    let mut problems = Vec::new();
    let mut groups: BTreeMap<String, Vec<IndexEntry>> = BTreeMap::new();
    for e in entries {
        let Some(ty) = doc::concept_type(&e.frontmatter) else {
            let got = e
                .frontmatter
                .get("type")
                .map(doc::py_repr)
                .unwrap_or_else(|| "None".into());
            problems.push((
                e.concept_id.clone(),
                e.path.clone(),
                format!("skipped: 'type' frontmatter must be a non-empty string, got {got}"),
            ));
            continue;
        };
        let stem = e
            .path
            .file_stem()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        groups.entry(ty.to_string()).or_default().push(IndexEntry {
            title: doc::inline_field(&e.frontmatter, "title").unwrap_or(stem),
            link: rel_posix(&e.path, dir).unwrap_or_default(),
            description: doc::inline_field(&e.frontmatter, "description"),
        });
    }

    let mut lines = Vec::new();
    for (ty, mut items) in groups {
        items.sort_by_key(|e| e.title.to_lowercase());
        lines.push(format!("# {}", title_case(&ty)));
        lines.push(String::new());
        lines.extend(items.iter().map(render_entry));
        lines.push(String::new());
    }

    let mut sub_entries = Vec::new();
    let mut sorted: Vec<&PathBuf> = subdirs.iter().collect();
    sorted.sort_by_key(|p| display(p).to_lowercase());
    for sub in sorted {
        let Some(rel) = rel_posix(sub, dir).filter(|r| !r.is_empty()) else {
            continue;
        };
        let meta_path = sub.join(metadata_file);
        let mut meta = doc::Frontmatter::new();
        if meta_path.is_file() {
            match std::fs::read_to_string(&meta_path)
                .map_err(|e| e.to_string())
                .and_then(|s| doc::parse_yaml_mapping(&s))
            {
                Ok(Some(m)) => {
                    for f in validate_meta(&m) {
                        problems.push((
                            String::new(),
                            meta_path.clone(),
                            format!("validation {}: {}", f.severity, f.message),
                        ));
                    }
                    meta = m;
                }
                Ok(None) => problems.push((
                    String::new(),
                    meta_path.clone(),
                    "content must be a YAML mapping".into(),
                )),
                Err(e) => problems.push((
                    String::new(),
                    meta_path.clone(),
                    format!("failed to parse metadata file: {e}"),
                )),
            }
        }
        sub_entries.push(IndexEntry {
            title: doc::inline_field(&meta, "title").unwrap_or_else(|| rel.clone()),
            link: format!("{rel}/"),
            description: doc::inline_field(&meta, "description"),
        });
    }
    if !sub_entries.is_empty() {
        lines.push("# Subdirectories".into());
        lines.push(String::new());
        lines.extend(sub_entries.iter().map(render_entry));
        lines.push(String::new());
    }
    Generated {
        body: lines.join("\n"),
        problems,
    }
}

/// Inline content of one list item's first block, as (event, offset) pairs.
type Inline<'a> = Vec<(Event<'a>, usize)>;

pub fn parse(content: &str) -> ParsedIndex {
    let mut parsed = ParsedIndex::default();
    let mut heading: Option<String> = None;
    let mut in_h1: Option<String> = None;
    let mut depth = 0usize;
    // Collecting the first block of a direct item of a top-level bullet list.
    let mut list_depth: Option<usize> = None;
    let mut item: Option<(Inline, bool)> = None; // (inline events, finished)

    for (event, range) in Parser::new_ext(content, Options::empty()).into_offset_iter() {
        match &event {
            Event::Start(Tag::Heading {
                level: pulldown_cmark::HeadingLevel::H1,
                ..
            }) if list_depth.is_none() => {
                in_h1 = Some(String::new());
            }
            Event::End(TagEnd::Heading(pulldown_cmark::HeadingLevel::H1)) if in_h1.is_some() => {
                if let Some(h) = in_h1.take() {
                    if let Some(prev) = heading.replace(h.trim().to_string()) {
                        let _ = prev;
                    }
                    parsed
                        .sections
                        .push((heading.clone().unwrap_or_default(), vec![]));
                }
            }
            Event::Text(t) | Event::Code(t) if in_h1.is_some() => {
                in_h1.as_mut().unwrap().push_str(t)
            }
            _ => {}
        }
        match event {
            Event::Start(Tag::List(None)) if depth == 0 && list_depth.is_none() => {
                list_depth = Some(depth + 1);
                depth += 1;
            }
            Event::Start(Tag::Item) if list_depth == Some(depth) => {
                item = Some((Vec::new(), false));
                depth += 1;
            }
            Event::End(TagEnd::Item) if list_depth == Some(depth - 1) => {
                depth -= 1;
                if let (Some((inline, _)), Some(h)) = (item.take(), heading.as_ref())
                    && !inline.is_empty()
                {
                    let line = line_of(content, inline[0].1);
                    match entry_from_inline(&inline) {
                        Ok(e) => parsed
                            .sections
                            .last_mut()
                            .expect("heading section")
                            .1
                            .push(e),
                        Err(msg) => parsed.problems.push((h.clone(), line, msg.into())),
                    }
                }
            }
            Event::End(TagEnd::List(_)) if list_depth == Some(depth) => {
                list_depth = None;
                depth -= 1;
            }
            Event::Start(Tag::Paragraph) if item.is_some() && list_depth == Some(depth - 1) => {
                depth += 1
            }
            Event::End(TagEnd::Paragraph) if item.is_some() && list_depth == Some(depth - 2) => {
                depth -= 1;
                if let Some((inline, done)) = item.as_mut() {
                    *done |= !inline.is_empty();
                }
            }
            Event::Start(_) => {
                depth += 1;
                if let Some((inline, done)) = item.as_mut() {
                    if matches!(
                        event,
                        Event::Start(Tag::Link { .. })
                            | Event::Start(Tag::Emphasis)
                            | Event::Start(Tag::Strong)
                            | Event::Start(Tag::Strikethrough)
                            | Event::Start(Tag::Image { .. })
                    ) {
                        if !*done {
                            inline.push((event, range.start));
                        }
                    } else {
                        *done |= !inline.is_empty();
                    }
                }
            }
            Event::End(_) => {
                depth -= 1;
                if let Some((inline, done)) = item.as_mut()
                    && !*done
                    && matches!(
                        event,
                        Event::End(TagEnd::Link)
                            | Event::End(TagEnd::Emphasis)
                            | Event::End(TagEnd::Strong)
                            | Event::End(TagEnd::Strikethrough)
                            | Event::End(TagEnd::Image)
                    )
                {
                    inline.push((event, range.start));
                }
            }
            other => {
                if let Some((inline, done)) = item.as_mut()
                    && !*done
                {
                    inline.push((other, range.start));
                }
            }
        }
    }
    parsed
}

/// Plain text of inline events (code keeps its backticks, breaks become spaces).
fn span_text(events: &[(Event, usize)]) -> String {
    let mut out = String::new();
    let mut image = 0;
    for (e, _) in events {
        match e {
            Event::Start(Tag::Image { .. }) => image += 1,
            Event::End(TagEnd::Image) => image -= 1,
            Event::Text(t) | Event::InlineHtml(t) | Event::Html(t) if image == 0 => out.push_str(t),
            Event::Code(t) if image == 0 => {
                out.push('`');
                out.push_str(t);
                out.push('`');
            }
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

fn entry_from_inline(inline: &[(Event, usize)]) -> Result<IndexEntry, &'static str> {
    let open = inline
        .iter()
        .position(|(e, _)| matches!(e, Event::Start(Tag::Link { .. })))
        .ok_or("skipped malformed index entry: missing link target")?;
    if !span_text(&inline[..open]).trim().is_empty() {
        return Err("skipped malformed index entry: entry link must be the first content");
    }
    let close = open
        + inline[open..]
            .iter()
            .position(|(e, _)| matches!(e, Event::End(TagEnd::Link)))
            .unwrap_or(inline.len() - open);
    let Event::Start(Tag::Link { dest_url, .. }) = &inline[open].0 else {
        unreachable!()
    };
    let link = md::normalize_link(dest_url);
    if link.is_empty() {
        return Err("skipped malformed index entry: missing link target");
    }
    let title = span_text(&inline[open + 1..close]);
    if title.is_empty() {
        return Err("skipped malformed index entry: missing link title");
    }
    let rest = inline.get(close + 1..).unwrap_or(&[]);
    let has_link = rest
        .iter()
        .any(|(e, _)| matches!(e, Event::Start(Tag::Link { .. })));
    let suffix = span_text(rest);
    let trimmed = suffix.trim_start();
    let separated = trimmed.len() < suffix.len()
        && trimmed.starts_with('-')
        && trimmed[1..].starts_with(char::is_whitespace);
    if has_link && !separated {
        return Err("skipped malformed index entry: additional links must be in a description");
    }
    if !separated && !suffix.trim().is_empty() {
        return Err("skipped malformed index entry: trailing text must be in a description");
    }
    let description = separated.then(|| trimmed[1..].trim_start().trim_end().to_string());
    Ok(IndexEntry {
        title,
        link,
        description,
    })
}

/// Advisory drift between a fresh regeneration and the committed index.
pub fn diff(generated_body: &str, committed: &ParsedIndex) -> Vec<Finding> {
    fn flatten(p: &ParsedIndex) -> BTreeMap<&str, (&str, &IndexEntry)> {
        let mut out = BTreeMap::new();
        for (h, entries) in &p.sections {
            for e in entries {
                out.insert(e.link.as_str(), (h.as_str(), e));
            }
        }
        out
    }
    let generated = parse(generated_body);
    let gen_flat = flatten(&generated);
    let com_flat = flatten(committed);
    let links: BTreeSet<&str> = gen_flat.keys().chain(com_flat.keys()).copied().collect();
    let mut findings = Vec::new();
    for link in links {
        let warn = |message: String| Finding::warning(message, Some(link.to_string()), None);
        match (gen_flat.get(link), com_flat.get(link)) {
            (Some((_, g)), None) => findings.push(warn(format!(
                "index.md is missing an entry for {} ({}); a fresh regeneration would include it",
                repr_str(link), repr_str(&g.title)
            ))),
            (None, Some((_, c))) => findings.push(warn(format!(
                "index.md entry {} ({}) does not correspond to any current concept; a fresh regeneration would drop it",
                repr_str(link), repr_str(&c.title)
            ))),
            (Some((gh, g)), Some((ch, c))) => {
                let mut changes = Vec::new();
                if gh != ch {
                    changes.push(format!("section changed from {} to {}", repr_str(ch), repr_str(gh)));
                }
                if g.title != c.title {
                    changes.push(format!("title changed from {} to {}", repr_str(&c.title), repr_str(&g.title)));
                }
                if g.description != c.description {
                    let r = |d: &Option<String>| d.as_deref().map(repr_str).unwrap_or_else(|| "None".into());
                    changes.push(format!("description changed from {} to {}", r(&c.description), r(&g.description)));
                }
                if !changes.is_empty() {
                    findings.push(warn(format!("index.md entry {} is stale: {}", repr_str(link), changes.join("; "))));
                }
            }
            (None, None) => {}
        }
    }
    for (heading, line, message) in &committed.problems {
        findings.push(Finding::warning(
            format!(
                "index.md contains unrecognized content under {}: {message}",
                repr_str(heading)
            ),
            Some(heading.clone()),
            Some(*line),
        ));
    }
    findings
}

/// The `okf_version` the root index should declare, and whether `existing` is
/// already equivalent to `body` plus that declaration. Equivalent means the
/// same parsed entries, so a file another okf wrote is left byte-for-byte.
fn root_version(bundle: &Bundle, existing: Option<&doc::Document>, force: bool) -> Option<String> {
    if bundle.okf_version.is_some() || force {
        return bundle.okf_version.clone();
    }
    let declared = existing?.frontmatter.get("okf_version")?.as_str()?;
    crate::config::parse_okf_version(declared)
        .ok()
        .map(|_| declared.to_string())
}

fn equivalent(existing: &str, body: &str, root_version: Option<&Option<String>>) -> bool {
    let Ok(d) = doc::parse(existing) else {
        return false;
    };
    let (old, new) = (parse(&d.body), parse(body));
    let same_body = old.problems.is_empty() && old.sections == new.sections;
    let same_version = match root_version {
        None => d.frontmatter.is_empty(),
        Some(v) => d.frontmatter.get("okf_version").and_then(Value::as_str) == v.as_deref(),
    };
    same_body && same_version
}

/// Root index content: keep the existing frontmatter text, with only the
/// `okf_version` line replaced.
fn render_root(existing: Option<&str>, body: &str, version: Option<&str>) -> String {
    let yaml = existing
        .and_then(|c| doc::split_frontmatter(c).ok())
        .and_then(|(y, _)| y)
        .unwrap_or("");
    let mut lines: Vec<String> = yaml
        .lines()
        .filter(|l| !l.starts_with("okf_version:"))
        .map(String::from)
        .collect();
    if let Some(v) = version {
        lines.insert(0, format!("okf_version: {}", repr_str(v)));
    }
    if lines.iter().all(|l| l.trim().is_empty()) {
        return body.to_string();
    }
    format!("---\n{}\n---\n{body}", lines.join("\n"))
}

pub struct DirResult {
    pub json: Value,
    pub line: String,
    pub failed: bool,
}

/// Generate and (when it differs) write one directory's `index.md`.
pub fn index_directory(
    bundle: &Bundle,
    config: &Config,
    manifest: &Manifest,
    dir: &Path,
    force: bool,
    label: &str,
) -> DirResult {
    let profile = config.profile_for(bundle);
    let meta = |m: &doc::Frontmatter| crate::validate::meta_findings(m, profile, &config.taxonomy);
    let (direct, subdirs) = entries_for_directory(dir, manifest);
    let generated = generate(
        dir,
        &direct,
        &subdirs,
        &bundle.directory_metadata_file,
        &meta,
    );
    let skipped = generated
        .problems
        .iter()
        .filter(|p| !p.0.is_empty())
        .count();
    let mut entries = direct.len() - skipped;

    let mut reserved: Vec<(String, String)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file() && crate::scan::is_reserved(&e.path(), bundle))
        .map(|e| {
            (
                display(&e.path()),
                e.file_name().to_string_lossy().into_owned(),
            )
        })
        .collect();
    reserved.sort_by_key(|r| r.1.to_lowercase());
    let path = dir.join("index.md");
    let existing = std::fs::read_to_string(&path).ok();
    let is_root = dir == bundle.bundle_root;
    let version = is_root.then(|| {
        root_version(
            bundle,
            existing
                .as_deref()
                .and_then(|c| doc::parse(c).ok())
                .as_ref(),
            force,
        )
    });
    let mut write_conflict = None;
    if existing
        .as_deref()
        .is_none_or(|c| !equivalent(c, &generated.body, version.as_ref()))
    {
        let content = match &version {
            Some(v) => render_root(existing.as_deref(), &generated.body, v.as_deref()),
            None => generated.body.clone(),
        };
        if let Err(e) = std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&path, content)) {
            write_conflict = Some(format!("could not write {}: {e}", display(&path)));
            entries = 0;
        }
    }

    let scan_problems: Vec<Value> = manifest
        .problems
        .iter()
        .filter(|p| p.path.starts_with(dir))
        .map(|p| json!({"path": display(&p.path), "kind": p.kind, "message": p.message}))
        .collect();
    let problems: Vec<Value> = generated
        .problems
        .iter()
        .map(|p| json!({"concept_id": p.0, "message": p.2}))
        .collect();

    let mut line = match &write_conflict {
        Some(c) => format!(
            "{c}\nindex.md for bundle '{}'{label} was not written due to the conflict above; the existing file is left unchanged.",
            bundle.name
        ),
        None => format!(
            "Wrote index.md for bundle '{}'{label}: {entries} entries, {} problems, {} scan errors",
            bundle.name,
            problems.len(),
            scan_problems.len()
        ),
    };
    if write_conflict.is_none() && entries == 0 && !reserved.is_empty() {
        let names: Vec<&str> = reserved.iter().map(|r| r.1.as_str()).collect();
        line.push_str(&format!(
            "\nNo index entries were written; {} file(s) in the target directory were excluded by reserved_filenames: {}",
            reserved.len(),
            names.join(", ")
        ));
    }
    let failed = !problems.is_empty() || !scan_problems.is_empty() || write_conflict.is_some();
    let json = json!({
        "path": display(&path),
        "entries": entries,
        "problems": problems,
        "scan_problems": scan_problems,
        "excluded_reserved_files": reserved.iter().map(|(p, f)| json!({"path": p, "filename": f})).collect::<Vec<_>>(),
        "write_conflict": write_conflict,
    });
    DirResult { json, line, failed }
}

/// A root `index.md` whose frontmatter or `okf_version` cannot be read makes writes unsafe.
pub fn write_safety_problem(bundle: &Bundle) -> Option<String> {
    let path = bundle.bundle_root.join("index.md");
    if !path.is_file() {
        return None;
    }
    let root = display(&bundle.bundle_root);
    let content = match std::fs::read_to_string(&path) {
        Ok(c) => c,
        Err(e) => {
            return Some(format!(
                "Refusing to write under bundle root {root}: could not read bundle root index.md: {e}"
            ));
        }
    };
    let d = match doc::parse(&content) {
        Ok(d) => d,
        Err(e) => {
            return Some(format!(
                "Refusing to write under bundle root {root}: could not parse bundle root index.md frontmatter: {e}"
            ));
        }
    };
    match d.frontmatter.get("okf_version") {
        None => None,
        Some(Value::String(v)) => crate::config::parse_okf_version(v)
            .err()
            .map(|e| format!("Refusing to write under bundle root {root}: {e}")),
        Some(other) => Some(format!(
            "Refusing to write under bundle root {root}: okf_version must be a string, got {}",
            doc::py_repr(other)
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_entries_and_problems() {
        let p = parse(
            "# Concept\n\n* [A *b*](a.md) - Desc with [link](x.md)\n* [C](my%20c.md)\n* text only\n\n# Subdirectories\n\n* [sub](sub/)\n",
        );
        assert_eq!(p.sections.len(), 2);
        assert_eq!(
            p.sections[0].1[0],
            IndexEntry {
                title: "A b".into(),
                link: "a.md".into(),
                description: Some("Desc with link".into())
            }
        );
        assert_eq!(p.sections[0].1[1].link, "my%20c.md");
        assert_eq!(
            p.problems,
            vec![(
                "Concept".into(),
                5,
                "skipped malformed index entry: missing link target".into()
            )]
        );
        assert_eq!(p.sections[1].1[0].link, "sub/");
    }

    #[test]
    fn equivalent_index_is_left_alone() {
        let body = "# Concept\n\n* [A \\& B](a.md) - x\n";
        assert!(equivalent(
            "* [A & B](a.md) - x\n"
                .replace("* ", "# Concept\n\n* ")
                .as_str(),
            body,
            None
        ));
        assert!(!equivalent("# Concept\n\n* [A](a.md)\n", body, None));
        assert!(equivalent(
            "---\nokf_version: '0.3'\n---\n# Concept\n\n* [A & B](a.md) - x\n",
            body,
            Some(&Some("0.3".into()))
        ));
        assert_eq!(
            render_root(
                Some("---\ntitle: T\nokf_version: '0.2'\n---\nold\n"),
                "new\n",
                Some("0.3")
            ),
            "---\nokf_version: '0.3'\ntitle: T\n---\nnew\n"
        );
        assert_eq!(render_root(None, "new\n", None), "new\n");
    }

    #[test]
    fn title_case_restarts_after_non_letters() {
        assert_eq!(title_case("how-to guide"), "How-To Guide");
        assert_eq!(title_case("concept"), "Concept");
    }

    #[test]
    fn rendered_index_round_trips() {
        let e = IndexEntry {
            title: "A [weird] *title*".into(),
            link: "my note.md".into(),
            description: Some("x_y & <z>".into()),
        };
        let p = parse(&format!("# Concept\n\n{}\n", render_entry(&e)));
        let got = &p.sections[0].1[0];
        assert_eq!(got.title, e.title);
        assert_eq!(got.description, e.description);
        assert_eq!(got.link, "my%20note.md");
    }
}
