//! Writers. Each edit touches only what it was asked to change: frontmatter
//! keys are replaced as text blocks, bodies keep their bytes, and a write whose
//! result equals the current data is a no-op.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::config::{Bundle, Config};
use crate::doc;
use crate::graph::{self, ConceptLink};
use crate::md;
use crate::paths::{display, resolve};

static ACTOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:[^\s/:]+/[^\s/:]+)|(?:human:\S+)|(?:process:\S+))$").unwrap()
});
static DATETIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"^(\d{4}-\d{2}-\d{2})[T ](\d{2}):(\d{2})(?::(\d{2})(\.\d{1,6})?)?(Z|z|[+-]\d{2}:?\d{2})?$",
    )
    .unwrap()
});
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").unwrap());
static TOP_KEY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"^(?:"([^"]+)"|'([^']+)'|([^\s:#][^:]*?))\s*:(?:\s|$)"#).unwrap()
});

/// A failed write: message and exit code.
pub type Fail = (String, u8);

fn fail1(m: impl Into<String>) -> Fail {
    (m.into(), 1)
}

// ---------- values ----------

pub fn validate_actor(value: &str, field: &str) -> Result<String, Fail> {
    if ACTOR.is_match(value) {
        Ok(value.to_string())
    } else {
        Err(fail1(format!(
            "{field} must be an actor string in the form '<producer>/<version>', 'human:<id>', or 'process:<id>' (OKF v0.2 §7): {}",
            doc::repr_str(value)
        )))
    }
}

fn valid_ymd(y: u32, m: u32, d: u32) -> bool {
    let leap = (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
    let days = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    y >= 1 && (1..=12).contains(&m) && d >= 1 && d <= days[m as usize - 1]
}

pub fn validate_date(value: &str, field: &str) -> Result<String, Fail> {
    let ok = DATE.captures(value).is_some_and(|c| {
        valid_ymd(
            c[1].parse().unwrap_or(0),
            c[2].parse().unwrap_or(0),
            c[3].parse().unwrap_or(0),
        )
    });
    if ok {
        Ok(value.to_string())
    } else {
        Err(fail1(format!(
            "{field} must be an ISO 8601 date (YYYY-MM-DD): {}",
            doc::repr_str(value)
        )))
    }
}

/// An offset-aware ISO 8601 datetime, canonicalised as `YYYY-MM-DD HH:MM:SS[.ffffff]+HH:MM`.
pub fn canonical_datetime(value: &str, field: &str) -> Result<String, Fail> {
    let bad = || {
        fail1(format!(
            "{field} must be an ISO 8601 datetime: {}",
            doc::repr_str(value)
        ))
    };
    let c = DATETIME.captures(value.trim()).ok_or_else(bad)?;
    validate_date(&c[1], field).map_err(|_| bad())?;
    let (h, m): (u32, u32) = (c[2].parse().unwrap_or(99), c[3].parse().unwrap_or(99));
    let s: u32 = c.get(4).map_or(Ok(0), |s| s.as_str().parse()).unwrap_or(99);
    if h > 23 || m > 59 || s > 59 {
        return Err(bad());
    }
    let offset = match c.get(6).map(|o| o.as_str()) {
        None => {
            return Err(fail1(format!(
                "{field} must include a UTC offset (e.g. a trailing 'Z'): {}",
                doc::repr_str(value)
            )));
        }
        Some("Z" | "z") => "+00:00".to_string(),
        Some(o) => {
            let digits = o[1..].replace(':', "");
            if digits[..2] > *"23" || digits[2..] > *"59" {
                return Err(bad());
            }
            format!("{}{}:{}", &o[..1], &digits[..2], &digits[2..])
        }
    };
    let frac = c
        .get(5)
        .map(|f| format!("{:0<7}", f.as_str()))
        .unwrap_or_default();
    let frac = frac.trim_end_matches('0').to_string();
    let frac = if frac == "." { String::new() } else { frac };
    Ok(format!("{} {h:02}:{m:02}:{s:02}{frac}{offset}", &c[1]))
}

/// Current UTC time as `YYYY-MM-DD HH:MM:SS+00:00` and its date.
pub fn now_utc() -> (String, String) {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let date = format!("{y:04}-{m:02}-{d:02}");
    (
        format!(
            "{date} {:02}:{:02}:{:02}+00:00",
            rem / 3600,
            rem % 3600 / 60,
            rem % 60
        ),
        date,
    )
}

// ---------- YAML text ----------

fn plain_ok(s: &str) -> bool {
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(?:[-+]?(?:\d[\d_]*)?\.?\d[\d_]*(?:[eE][-+]?\d+)?|0x[0-9a-fA-F_]+|0o[0-7_]+|0b[01_]+|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN)|[-+]?\d+(?::[0-5]?\d)+)$").unwrap()
    });
    const SPECIAL: [&str; 12] = [
        "true", "false", "yes", "no", "on", "off", "null", "y", "n", "~", "<<", "=",
    ];
    if DATE.is_match(s) || DATETIME.is_match(s) {
        return true; // timestamps stay plain, as okf-core writes them
    }
    !s.is_empty()
        && s.trim() == s
        && !s.starts_with(|c: char| "-?:,[]{}#&*!|>'\"%@`".contains(c))
        && !s.contains(": ")
        && !s.contains(" #")
        && !s.ends_with(':')
        && !s.contains(['\n', '\r', '\t'])
        && !SPECIAL.contains(&s.to_lowercase().as_str())
        && !NUMBER.is_match(s)
}

fn scalar(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) if plain_ok(s) => s.clone(),
        Value::String(s) if !s.contains(['\n', '\r']) => format!("'{}'", s.replace('\'', "''")),
        Value::String(s) => serde_json::to_string(s).unwrap_or_default(),
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

/// `key: value` in block style, PyYAML layout (list items not indented under a key).
fn emit(key: &str, v: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match v {
        Value::Object(m) if !m.is_empty() => {
            out.push_str(&format!("{pad}{key}:\n"));
            for (k, x) in m {
                emit(&scalar(&Value::String(k.clone())), x, indent + 2, out);
            }
        }
        Value::Array(a) if !a.is_empty() => {
            out.push_str(&format!("{pad}{key}:\n"));
            for item in a {
                emit_item(item, indent, out);
            }
        }
        Value::Object(_) => out.push_str(&format!("{pad}{key}: {{}}\n")),
        Value::Array(_) => out.push_str(&format!("{pad}{key}: []\n")),
        other => out.push_str(&format!("{pad}{key}: {}\n", scalar(other))),
    }
}

fn emit_item(item: &Value, indent: usize, out: &mut String) {
    let pad = " ".repeat(indent);
    match item {
        Value::Object(m) if !m.is_empty() => {
            let mut inner = String::new();
            for (k, x) in m {
                emit(
                    &scalar(&Value::String(k.clone())),
                    x,
                    indent + 2,
                    &mut inner,
                );
            }
            // The first key shares the `- ` line.
            out.push_str(&format!("{pad}- {}", &inner[indent + 2..]));
        }
        Value::Array(a) if !a.is_empty() => {
            out.push_str(&format!("{pad}-\n"));
            for x in a {
                emit_item(x, indent + 2, out);
            }
        }
        other => out.push_str(&format!("{pad}- {}\n", scalar(other))),
    }
}

/// Frontmatter lines and body, splitting on the `---` delimiters.
fn split(content: &str) -> Result<(Vec<String>, String), Fail> {
    match doc::split_frontmatter(content).map_err(fail1)? {
        (Some(yaml), body) => Ok((yaml.lines().map(String::from).collect(), body.to_string())),
        (None, body) => Ok((Vec::new(), body.to_string())),
    }
}

fn top_key(line: &str) -> Option<String> {
    let c = TOP_KEY.captures(line)?;
    c.get(1)
        .or(c.get(2))
        .or(c.get(3))
        .map(|m| m.as_str().trim().to_string())
}

/// The line range of a top-level key's block: its line plus indented,
/// list-item and blank continuation lines.
fn key_range(lines: &[String], key: &str) -> Option<(usize, usize)> {
    let start = lines
        .iter()
        .position(|l| top_key(l).as_deref() == Some(key))?;
    let mut end = start + 1;
    while end < lines.len() {
        let l = &lines[end];
        if l.trim().is_empty() || l.starts_with([' ', '\t']) || l.starts_with("- ") || l == "-" {
            end += 1;
        } else {
            break;
        }
    }
    while end > start + 1 && lines[end - 1].trim().is_empty() {
        end -= 1;
    }
    Some((start, end))
}

fn assemble(lines: &[String], body: &str) -> String {
    format!(
        "---\n{}---\n{body}",
        lines.iter().map(|l| format!("{l}\n")).collect::<String>()
    )
}

/// Replace (or append) one top-level frontmatter key, leaving every other line as it is.
pub fn set_key(content: &str, key: &str, value: &Value) -> Result<String, Fail> {
    let (mut lines, body) = split(content)?;
    let mut block = String::new();
    emit(&scalar(&Value::String(key.into())), value, 0, &mut block);
    let new: Vec<String> = block.lines().map(String::from).collect();
    match key_range(&lines, key) {
        Some((s, e)) => {
            lines.splice(s..e, new);
        }
        None => lines.extend(new),
    }
    Ok(assemble(&lines, &body))
}

/// Append one item to a top-level block list, keeping existing items' text.
/// Falls back to rewriting the key when the value is not a block list.
fn append_item(content: &str, key: &str, all: &Value, item: &Value) -> Result<String, Fail> {
    let (mut lines, body) = split(content)?;
    if let Some((s, e)) = key_range(&lines, key)
        && lines[s].trim_end().ends_with(':')
        && let Some(first) = lines[s + 1..e]
            .iter()
            .find(|l| l.trim_start().starts_with('-'))
    {
        let indent = first.len() - first.trim_start().len();
        let mut text = String::new();
        emit_item(item, indent, &mut text);
        lines.splice(e..e, text.lines().map(String::from));
        return Ok(assemble(&lines, &body));
    }
    set_key(content, key, all)
}

// ---------- targets ----------

fn resolve_document_path(bundle: &Bundle, raw: &str) -> Result<PathBuf, Fail> {
    let root = &bundle.bundle_root;
    let raw = Path::new(raw);
    let candidate = if raw.is_absolute() {
        raw.to_path_buf()
    } else {
        root.join(raw)
    };
    if candidate.is_symlink() {
        return Err(fail1("Document change target must not be a symbolic link"));
    }
    let resolved = resolve(&candidate);
    if !resolved.starts_with(root) {
        return Err(fail1(format!(
            "Document change target is outside bundle root {}",
            display(root)
        )));
    }
    Ok(resolved)
}

/// A bundle-relative or absolute document path, inside the bundle and not a symlink.
pub fn resolve_target(bundle: &Bundle, raw: &str, allow_missing: bool) -> Result<PathBuf, Fail> {
    let resolved = resolve_document_path(bundle, raw)?;
    if !resolved.exists() {
        if !allow_missing {
            return Err(fail1("Document change target does not exist"));
        }
        if let Some(parent) = resolved.parent().filter(|p| !p.is_dir()) {
            return Err(fail1(format!(
                "Document change target's parent directory does not exist: {}",
                display(parent)
            )));
        }
    }
    Ok(resolved)
}

fn read(path: &Path) -> Result<String, Fail> {
    std::fs::read_to_string(path)
        .map_err(|e| fail1(format!("could not read {}: {e}", display(path))))
}

fn write(path: &Path, content: &str) -> Result<(), Fail> {
    std::fs::write(path, content)
        .map_err(|e| fail1(format!("could not write {}: {e}", display(path))))
}

/// Outcome of one document edit: (path, changed).
pub struct Edit {
    pub path: PathBuf,
    pub changed: bool,
}

/// Plan `edit` on the document at `raw`, then write it unless `dry_run` or unchanged.
fn edit_document(
    bundle: &Bundle,
    raw: &str,
    dry_run: bool,
    edit: impl FnOnce(&str, &Map<String, Value>) -> Result<Option<String>, Fail>,
) -> Result<Edit, Fail> {
    let path = resolve_target(bundle, raw, false)?;
    let content = read(&path)?;
    let fm = doc::parse(&content).map_err(fail1)?.frontmatter;
    let next = edit(&content, &fm)?;
    let changed = next.as_deref().is_some_and(|n| n != content);
    if changed && !dry_run {
        write(&path, next.as_deref().unwrap_or_default())?;
    }
    Ok(Edit { path, changed })
}

fn same_instant(a: &Value, canonical: &str) -> bool {
    a.as_str()
        .and_then(|s| canonical_datetime(s, "").ok())
        .as_deref()
        == Some(canonical)
}

// ---------- stamps ----------

pub fn stamp_generated(
    bundle: &Bundle,
    raw: &str,
    by: &str,
    at: Option<&str>,
    dry_run: bool,
) -> Result<Edit, Fail> {
    let by = validate_actor(by, "generated.by")?;
    let at = match at {
        Some(a) => canonical_datetime(a, "generated.at")?,
        None => now_utc().0,
    };
    edit_document(bundle, raw, dry_run, |content, fm| {
        let current = fm.get("generated");
        let same = current.and_then(|g| g.get("by")).and_then(Value::as_str) == Some(by.as_str())
            && current
                .and_then(|g| g.get("at"))
                .is_some_and(|v| same_instant(v, &at))
            && current
                .and_then(Value::as_object)
                .is_some_and(|m| m.len() == 2);
        if same {
            return Ok(None);
        }
        set_key(content, "generated", &json!({"by": by, "at": at})).map(Some)
    })
}

pub fn stamp_verified(
    bundle: &Bundle,
    raw: &str,
    by: &str,
    at: Option<&str>,
    dry_run: bool,
) -> Result<Edit, Fail> {
    let by = validate_actor(by, "verified.by")?;
    let at = match at {
        Some(a) => canonical_datetime(a, "verified.at")?,
        None => now_utc().0,
    };
    edit_document(bundle, raw, dry_run, |content, fm| {
        let mut events = match fm.get("verified") {
            None | Some(Value::Null) => vec![],
            Some(v @ Value::Object(_)) => vec![v.clone()],
            Some(Value::Array(a)) => a.clone(),
            Some(other) => {
                return Err(fail1(format!(
                    "Existing 'verified' frontmatter must be a mapping or list, got {}",
                    doc::py_repr(other)
                )));
            }
        };
        let present = events.iter().any(|e| {
            e.get("by").and_then(Value::as_str) == Some(by.as_str())
                && e.get("at").is_some_and(|v| same_instant(v, &at))
        });
        if present {
            return Ok(None);
        }
        let item = json!({"by": by, "at": at});
        events.push(item.clone());
        let all = Value::Array(events);
        match fm.get("verified") {
            Some(Value::Array(_)) => append_item(content, "verified", &all, &item).map(Some),
            _ => set_key(content, "verified", &all).map(Some),
        }
    })
}

/// Set one top-level scalar field unless it already holds `value`.
pub fn stamp_field(
    bundle: &Bundle,
    raw: &str,
    key: &str,
    value: &str,
    dry_run: bool,
) -> Result<Edit, Fail> {
    edit_document(bundle, raw, dry_run, |content, fm| {
        if fm.get(key).and_then(Value::as_str) == Some(value) {
            return Ok(None);
        }
        set_key(content, key, &Value::String(value.into())).map(Some)
    })
}

pub struct SourceArgs {
    pub resource: String,
    pub id: Option<String>,
    pub title: Option<String>,
    pub author: Option<String>,
    pub usage_count: Option<u64>,
    pub last_modified: Option<String>,
}

pub fn source_add(bundle: &Bundle, raw: &str, a: &SourceArgs, dry_run: bool) -> Result<Edit, Fail> {
    if a.resource.is_empty() {
        return Err(fail1(
            "sources entry must have a non-empty string 'resource'",
        ));
    }
    let mut entry = Map::new();
    entry.insert("resource".into(), json!(a.resource));
    if let Some(id) = a.id.as_deref().filter(|i| !i.is_empty()) {
        entry.insert("id".into(), json!(id));
    }
    if let Some(t) = &a.title {
        entry.insert("title".into(), json!(t));
    }
    if let Some(au) = &a.author {
        entry.insert("author".into(), json!(validate_actor(au, "author")?));
    }
    if let Some(n) = a.usage_count {
        entry.insert("usage_count".into(), json!(n));
    }
    if let Some(d) = &a.last_modified {
        entry.insert(
            "last_modified".into(),
            json!(validate_date(d, "last_modified")?),
        );
    }
    let identity = |e: &Value| {
        e.get("id")
            .and_then(Value::as_str)
            .filter(|s| !s.is_empty())
            .or(e.get("resource").and_then(Value::as_str))
            .map(String::from)
    };
    let item = Value::Object(entry);
    let wanted = identity(&item);
    edit_document(bundle, raw, dry_run, |content, fm| {
        let mut list = match fm.get("sources") {
            None | Some(Value::Null) => vec![],
            Some(Value::Array(a)) => a.clone(),
            Some(other) => {
                return Err(fail1(format!(
                    "Existing 'sources' frontmatter must be a list, got {}",
                    doc::py_repr(other)
                )));
            }
        };
        for e in &list {
            if e.get("resource")
                .and_then(Value::as_str)
                .is_none_or(str::is_empty)
            {
                return Err(fail1(format!(
                    "Existing sources entry must have a non-empty string 'resource': {}",
                    doc::py_repr(e)
                )));
            }
        }
        if list.iter().any(|e| identity(e) == wanted) {
            return Ok(None);
        }
        list.push(item.clone());
        let all = Value::Array(list);
        match fm.get("sources") {
            Some(Value::Array(_)) => append_item(content, "sources", &all, &item).map(Some),
            _ => set_key(content, "sources", &all).map(Some),
        }
    })
}

// ---------- log ----------

/// Add `* [**Kind**: ]content` under `## date`, keeping sections newest first.
pub fn log_insert(content: &str, date: &str, entry: &str) -> String {
    let mut lines: Vec<String> = content.lines().map(String::from).collect();
    let body_start = doc::split_frontmatter(content)
        .ok()
        .and_then(|(y, _)| y)
        .map_or(0, |y| y.lines().count() + 2);
    let headings: Vec<(usize, String)> =
        md::top_level_headings(&lines[body_start.min(lines.len())..].join("\n"))
            .into_iter()
            .filter(|h| h.level <= 2)
            .map(|h| {
                (
                    h.line - 1 + body_start,
                    if h.level == 2 { h.text } else { String::new() },
                )
            })
            .collect();
    let item = format!("* {entry}");
    if let Some(i) = headings.iter().position(|(_, d)| d == date) {
        let end = headings.get(i + 1).map_or(lines.len(), |h| h.0);
        let mut at = end;
        while at > headings[i].0 + 1 && lines[at - 1].trim().is_empty() {
            at -= 1;
        }
        lines.insert(at, item);
    } else {
        let before = headings
            .iter()
            .find(|(_, d)| !d.is_empty() && d.as_str() < date)
            .map(|h| h.0);
        let section = vec![format!("## {date}"), item];
        match before {
            Some(at) => {
                lines.splice(at..at, section.into_iter().chain([String::new()]));
            }
            None => {
                while lines.last().is_some_and(|l| l.trim().is_empty()) {
                    lines.pop();
                }
                if !lines.is_empty() {
                    lines.push(String::new());
                }
                lines.extend(section);
            }
        }
    }
    lines.join("\n") + "\n"
}

pub fn log_append(
    bundle: &Bundle,
    content: &str,
    date: Option<&str>,
    kind: Option<&str>,
    dry_run: bool,
) -> Result<Edit, Fail> {
    if content.trim().is_empty() {
        return Err(fail1("log entry content must not be empty"));
    }
    let date = match date {
        Some(d) => validate_date(d, "--date")
            .map_err(|(m, _)| (format!("Invalid --date value {}: {m}", doc::repr_str(d)), 2))?,
        None => now_utc().1,
    };
    let entry = match kind.filter(|k| !k.trim().is_empty()) {
        Some(k) => format!("**{}**: {}", k.trim(), content.trim()),
        None => content.trim().to_string(),
    };
    let path = resolve_target(bundle, "log.md", true)?;
    let existing = if path.exists() {
        read(&path)?
    } else {
        String::new()
    };
    if !dry_run {
        write(&path, &log_insert(&existing, &date, &entry))?;
    }
    Ok(Edit {
        path,
        changed: true,
    })
}

// ---------- move ----------

/// The rewritten href for a link that pointed at `original`, now at `new_path`.
fn rebased_target(original: &str, from_dir: &Path, new_path: &Path, root: &Path) -> String {
    let cut = original.find(['#', '?']).unwrap_or(original.len());
    let suffix = &original[cut..];
    let href = if original.starts_with('/') {
        format!("/{}", md::relative_href(new_path, root))
    } else {
        md::relative_href(new_path, from_dir)
    };
    format!("{href}{suffix}")
}

/// Replace link destinations whose normalised form is a key of `rewrites`.
pub fn rewrite_links(body: &str, rewrites: &BTreeMap<String, String>) -> String {
    static INLINE_DEST: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"\]\(\s*(<[^>\n]*>|[^\s()<>]+(?:\([^\s()]*\)[^\s()<>]*)*)").unwrap()
    });
    static REF_DEF: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?m)^ {0,3}\[[^\]]+\]:[ \t]*(<[^>\n]*>|\S+)").unwrap());
    use pulldown_cmark::{Event, Options, Parser, Tag};
    // Only rewrite inside real links and outside code blocks.
    let mut links = Vec::new();
    let mut code = Vec::new();
    for (e, r) in Parser::new_ext(body, Options::empty()).into_offset_iter() {
        match e {
            Event::Start(Tag::Link { .. }) => links.push(r),
            Event::Start(Tag::CodeBlock(_)) | Event::Code(_) | Event::Html(_) => code.push(r),
            _ => {}
        }
    }
    let in_any = |rs: &[std::ops::Range<usize>], i: usize| rs.iter().any(|r| r.contains(&i));
    let mut edits: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for (re, inline) in [(&*INLINE_DEST, true), (&*REF_DEF, false)] {
        for c in re.captures_iter(body) {
            let m = c.get(1).expect("group");
            if (inline && !in_any(&links, m.start())) || (!inline && in_any(&code, m.start())) {
                continue;
            }
            let raw = m.as_str();
            let dest = raw
                .strip_prefix('<')
                .and_then(|r| r.strip_suffix('>'))
                .unwrap_or(raw);
            if let Some(new) = rewrites.get(&md::normalize_link(dest)) {
                edits.push((m.range(), new.clone()));
            }
        }
    }
    edits.sort_by_key(|e| std::cmp::Reverse(e.0.start));
    let mut out = body.to_string();
    for (range, new) in edits {
        out.replace_range(range, &new);
    }
    out
}

pub struct MoveOutcome {
    pub source: PathBuf,
    pub dest: PathBuf,
    pub moved: bool,
    pub updated: Vec<PathBuf>,
    pub regenerated: Vec<PathBuf>,
}

pub fn move_concept(
    bundle: &Bundle,
    config: &Config,
    source: &str,
    dest: &str,
    dry_run: bool,
) -> Result<MoveOutcome, Fail> {
    let root = &bundle.bundle_root;
    let src = resolve_target(bundle, source, false)?;
    let dst = resolve_document_path(bundle, dest)?;
    let source_id = graph::concept_id_for(&src, bundle)
        .ok_or_else(|| fail1(format!("{} is not a concept path", display(&src))))?;
    graph::concept_id_for(&dst, bundle)
        .ok_or_else(|| fail1(format!("{} is not a concept path", display(&dst))))?;
    if src == dst {
        return Ok(MoveOutcome {
            source: src,
            dest: dst,
            moved: false,
            updated: vec![],
            regenerated: vec![],
        });
    }
    if dst.exists() {
        return Err(fail1(format!(
            "Move destination already exists: {}",
            display(&dst)
        )));
    }
    let g = graph::build(bundle);
    let failed: Vec<String> = g
        .manifest
        .problems
        .iter()
        .filter(|p| p.kind.ends_with("-error"))
        .map(|p| display(&p.path))
        .collect();
    if !failed.is_empty() {
        return Err(fail1(format!(
            "Cannot reliably find every file referencing this concept: {} file(s) failed to scan and may contain undetected links: {}",
            failed.len(),
            failed.join(", ")
        )));
    }
    let dest_dir = dst.parent().unwrap_or(root);
    let mut by_file: BTreeMap<PathBuf, BTreeMap<String, String>> = BTreeMap::new();
    let mut add = |l: &ConceptLink, from_dir: &Path, new_path: &Path| {
        by_file.entry(l.source_path.clone()).or_default().insert(
            l.target.clone(),
            rebased_target(&l.target, from_dir, new_path, root),
        );
    };
    for l in g
        .links
        .iter()
        .filter(|l| l.target_concept_id.as_deref() == Some(source_id.as_str()))
    {
        let from = if l.source_path == src {
            dest_dir
        } else {
            l.source_path.parent().unwrap_or(root)
        };
        add(l, from, &dst);
    }
    for l in g.links.iter().filter(|l| {
        l.source_concept_id == source_id
            && l.target_concept_id.as_deref() != Some(source_id.as_str())
    }) {
        add(l, dest_dir, &l.target_path);
    }
    if !dry_run {
        std::fs::create_dir_all(dest_dir)
            .map_err(|e| fail1(format!("could not create {}: {e}", display(dest_dir))))?;
    }
    let mut updated = Vec::new();
    for (file, rewrites) in &by_file {
        let content = read(file)?;
        let (_, body) = doc::split_frontmatter(&content).map_err(fail1)?;
        let new_body = rewrite_links(body, rewrites);
        if new_body != body {
            if !dry_run {
                let head = &content[..content.len() - body.len()];
                write(file, &format!("{head}{new_body}"))?;
            }
            updated.push(file.clone());
        }
    }
    let mut regenerated = Vec::new();
    if !dry_run {
        std::fs::rename(&src, &dst)
            .map_err(|e| fail1(format!("could not move {}: {e}", display(&src))))?;
        let manifest = crate::scan::scan(bundle);
        let mut dirs: Vec<&Path> = vec![src.parent().unwrap_or(root), dest_dir];
        dirs.sort();
        dirs.dedup();
        for d in dirs.into_iter().filter(|d| d.join("index.md").is_file()) {
            crate::index::index_directory(bundle, config, &manifest, d, false, "");
            regenerated.push(d.join("index.md"));
        }
    }
    updated.sort();
    Ok(MoveOutcome {
        source: src,
        dest: dst,
        moved: true,
        updated,
        regenerated,
    })
}

// ---------- graph-repair, stable-id ----------

/// No repair plugins exist in okf-rs, so every broken link is reported unresolved.
pub fn graph_repair(bundle: &Bundle, dry_run: bool) -> (Value, String) {
    let g = graph::build(bundle);
    let unresolved: Vec<Value> = g
        .broken_links
        .iter()
        .map(|l| json!({"link": l.to_json(), "reason": "no-plugin-registered"}))
        .collect();
    let files = if dry_run {
        "would_update_files"
    } else {
        "updated_files"
    };
    let out = json!({"bundle": bundle.name, files: [], "resolved_links": [], "unresolved_links": unresolved});
    let verb = if dry_run {
        "Dry run: would resolve"
    } else {
        "Resolved"
    };
    (
        out,
        format!("{verb} 0 link(s), {} unresolved", unresolved.len()),
    )
}

/// Returns (id to print, stderr note).
pub fn stable_id(
    bundle: &Bundle,
    concept_id: &str,
    force: bool,
    write_back: bool,
) -> Result<(String, Option<String>), Fail> {
    let Some(field) = &bundle.stable_id_field else {
        return Err((
            format!(
                "stable_id_field is not configured for bundle '{}'",
                bundle.name
            ),
            2,
        ));
    };
    if concept_id.is_empty()
        || concept_id.starts_with('/')
        || concept_id
            .split('/')
            .any(|p| p == ".." || p == "." || p.is_empty())
    {
        return Err((
            format!("Invalid concept ID: {}", doc::repr_str(concept_id)),
            2,
        ));
    }
    let path = bundle.bundle_root.join(format!("{concept_id}.md"));
    if !path.is_file() {
        return Err(fail1(format!("Concept file not found: {}", display(&path))));
    }
    let content = read(&path)?;
    let fm = doc::parse(&content)
        .map_err(|e| fail1(format!("Error reading/parsing concept document: {e}")))?
        .frontmatter;
    let existing = fm
        .get(field)
        .filter(|v| !v.is_null() && v.as_str().is_none_or(|s| !s.trim().is_empty()));
    if let (Some(v), false) = (existing, force) {
        return Ok((doc::py_str(v).trim().to_string(), None));
    }
    let id = uuid::Uuid::new_v4().to_string();
    if write_back {
        write(
            &path,
            &set_key(&content, field, &Value::String(id.clone()))?,
        )?;
        let note = format!("Wrote stable ID {id} to {}", display(&path));
        return Ok((id, Some(note)));
    }
    Ok((id, None))
}

/// Append `- [title](href)` bullets under the `level` heading `heading`
/// (created at the end when absent), skipping any href the section already
/// links. Text outside the insertion point keeps its bytes.
pub fn append_section_links(
    content: &str,
    heading: &str,
    level: u8,
    items: &[(String, String)],
) -> String {
    let body_start = match doc::split_frontmatter(content) {
        Ok((_, body)) => content.len() - body.len(),
        Err(_) => 0,
    };
    let body = &content[body_start..];
    let line_starts: Vec<usize> = std::iter::once(0)
        .chain(body.match_indices('\n').map(|(i, _)| i + 1))
        .collect();
    let at_line = |line: usize| line_starts.get(line - 1).copied().unwrap_or(body.len());
    let headings = md::top_level_headings(body);
    let found = headings
        .iter()
        .position(|h| h.level == level && h.text == heading.trim());
    let (start, end) = match found {
        Some(i) => {
            let start = at_line(headings[i].line + 1);
            let end = headings[i + 1..]
                .iter()
                .find(|h| h.level <= level)
                .map_or(body.len(), |h| at_line(h.line));
            (start.min(end), end)
        }
        None => (body.len(), body.len()),
    };
    let section = &body[start..end];
    let mut seen: std::collections::HashSet<String> = md::links(section)
        .iter()
        .map(|l| md::normalize_link(&l.target))
        .collect();
    let lines: Vec<String> = items
        .iter()
        .filter(|(_, href)| seen.insert(md::normalize_link(href)))
        .map(|(title, href)| format!("- {}", md::render_link(title, href)))
        .collect();
    if lines.is_empty() {
        return content.to_string();
    }
    let block = lines.join("\n");
    let abs = |i: usize| body_start + i;
    if found.is_none() {
        let kept = content.trim_end();
        let gap = if kept.is_empty() { "" } else { "\n\n" };
        return format!(
            "{kept}{gap}{} {}\n\n{block}\n",
            "#".repeat(level.into()),
            heading.trim()
        );
    }
    let kept = section.trim_end();
    let last = kept.lines().last().unwrap_or("").trim_start();
    let sep = if kept.is_empty() || last.starts_with("- ") || last.starts_with("* ") {
        "\n"
    } else {
        "\n\n"
    };
    let rest = &section[kept.len()..];
    let tail = if abs(end) < content.len() && rest.matches('\n').count() < 2 {
        "\n\n"
    } else if rest.is_empty() {
        "\n"
    } else {
        rest
    };
    format!(
        "{}{sep}{block}{tail}{}",
        &content[..abs(start + kept.len())],
        &content[abs(end)..]
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn datetimes_canonicalise() {
        assert_eq!(
            canonical_datetime("2026-12-10T13:00:00Z", "a").unwrap(),
            "2026-12-10 13:00:00+00:00"
        );
        assert_eq!(
            canonical_datetime("2026-12-10 13:00:00.500+0100", "a").unwrap(),
            "2026-12-10 13:00:00.5+01:00"
        );
        assert!(
            canonical_datetime("2026-12-10T13:00:00+24:00", "a").is_err()
                && canonical_datetime("2026-12-10T13:00:00+01:60", "a").is_err()
        );
        assert!(
            canonical_datetime("2026-12-10T13:00:00", "a")
                .unwrap_err()
                .0
                .contains("UTC offset")
        );
        assert!(validate_date("2027-02-29", "d").is_err());
        assert_eq!(now_utc().1.len(), 10);
    }

    #[test]
    fn set_key_replaces_only_its_block() {
        let doc = "---\ntype: c\ngenerated:\n  by: x\n  at: y\ntitle: T # keep\n---\nbody\n";
        let out = set_key(
            doc,
            "generated",
            &json!({"by": "human:r", "at": "2026-01-01 00:00:00+00:00"}),
        )
        .unwrap();
        assert_eq!(
            out,
            "---\ntype: c\ngenerated:\n  by: human:r\n  at: 2026-01-01 00:00:00+00:00\ntitle: T # keep\n---\nbody\n"
        );
        assert_eq!(
            set_key("body\n", "status", &json!("draft")).unwrap(),
            "---\nstatus: draft\n---\nbody\n"
        );
        assert_eq!(scalar(&json!("https://x.y/z: a")), "'https://x.y/z: a'");
        assert_eq!(scalar(&json!("123")), "'123'");
        assert_eq!(scalar(&json!("yes")), "'yes'");
    }

    #[test]
    fn appended_items_keep_existing_text() {
        let doc = "---\nsources:\n  - resource: \"a\"   # note\n---\n";
        let item = json!({"resource": "b", "id": "s2"});
        let out = append_item(doc, "sources", &json!([]), &item).unwrap();
        assert_eq!(
            out,
            "---\nsources:\n  - resource: \"a\"   # note\n  - resource: b\n    id: s2\n---\n"
        );
        let parsed = doc::parse(&out).unwrap().frontmatter;
        assert_eq!(parsed["sources"][1]["id"], "s2");
    }

    #[test]
    fn log_sections_stay_newest_first() {
        let a = log_insert("", "2026-12-01", "Earlier");
        let b = log_insert(&a, "2026-12-10", "**Update**: Later");
        let c = log_insert(&b, "2026-12-01", "Again");
        assert_eq!(
            c,
            "## 2026-12-10\n* **Update**: Later\n\n## 2026-12-01\n* Earlier\n* Again\n"
        );
        let d = log_insert("# Log\n\n## 2026-12-10\n* x\n", "2026-11-01", "old");
        assert_eq!(d, "# Log\n\n## 2026-12-10\n* x\n\n## 2026-11-01\n* old\n");
    }

    #[test]
    fn rewrites_inline_and_reference_links() {
        let r = BTreeMap::from([("beta.md".to_string(), "../archive/b.md".to_string())]);
        let out = rewrite_links(
            "See [B](beta.md) and [c][1] and `[x](beta.md)`... [d](<beta.md> \"t\")\n\n[1]: beta.md\n",
            &r,
        );
        assert_eq!(
            out,
            "See [B](../archive/b.md) and [c][1] and `[x](beta.md)`... [d](../archive/b.md \"t\")\n\n[1]: ../archive/b.md\n"
        );
        assert_eq!(
            rebased_target(
                "/notes/beta.md#x",
                Path::new("/r/notes"),
                Path::new("/r/a b/c.md"),
                Path::new("/r")
            ),
            "/a%20b/c.md#x"
        );
    }
    #[test]
    fn section_links_append_once() {
        let items = vec![
            ("Beta".to_string(), "beta.md".to_string()),
            ("G_x".into(), "sub/g.md".into()),
        ];
        let doc = "---\ntype: note\n---\n# A\n\nText.\n";
        let once = append_section_links(doc, "See also", 2, &items);
        assert_eq!(
            once,
            "---\ntype: note\n---\n# A\n\nText.\n\n## See also\n\n- [Beta](beta.md)\n- [G_x](sub/g.md)\n"
        );
        assert_eq!(append_section_links(&once, "See also", 2, &items), once);
        let existing = "# A\n\n## See also\n\n- [Beta](beta.md)\n\n## Notes\n\nx\n";
        assert_eq!(
            append_section_links(existing, "See also", 2, &items),
            "# A\n\n## See also\n\n- [Beta](beta.md)\n- [G_x](sub/g.md)\n\n## Notes\n\nx\n"
        );
        let prose = "## See also\n\nSome text.\n";
        assert_eq!(
            append_section_links(prose, "See also", 2, &items[..1]),
            "## See also\n\nSome text.\n\n- [Beta](beta.md)\n"
        );
    }

    #[test]
    fn section_links_edge_layouts() {
        let items = [("B".to_string(), "b.md".to_string())];
        assert_eq!(
            append_section_links("---\ntitle: A\n---\n", "See also", 2, &items),
            "---\ntitle: A\n---\n\n## See also\n\n- [B](b.md)\n"
        );
        assert_eq!(
            append_section_links("# A\n\n## See also\n## Next\n", "See also", 2, &items),
            "# A\n\n## See also\n\n- [B](b.md)\n\n## Next\n"
        );
        assert_eq!(
            append_section_links(
                "## See also\r\n\r\nText\r\n \r\n## Next\r\n",
                "See also",
                2,
                &items
            ),
            "## See also\r\n\r\nText\n\n- [B](b.md)\r\n \r\n## Next\r\n"
        );
    }
}
