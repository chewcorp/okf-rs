//! `okf validate`: concept, provenance, attribution, index drift and log checks.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::PathBuf;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value, json};

use crate::config::{Bundle, Config, Profile, Taxonomy};
use crate::doc::{self, Frontmatter, py_repr};
use crate::scan::{self, Manifest};
use crate::{index, md};

#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub severity: &'static str,
    pub message: String,
    pub field: Option<String>,
    pub line: Option<usize>,
}

impl Finding {
    pub fn error(message: impl Into<String>, field: Option<String>, line: Option<usize>) -> Self {
        Finding {
            severity: "error",
            message: message.into(),
            field,
            line,
        }
    }

    pub fn warning(message: impl Into<String>, field: Option<String>, line: Option<usize>) -> Self {
        Finding {
            severity: "warning",
            message: message.into(),
            field,
            line,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({"severity": self.severity, "message": self.message, "field": self.field, "line": self.line})
    }
}

pub type Findings = BTreeMap<PathBuf, Vec<Finding>>;

const STANDARD_FIELDS: [&str; 13] = [
    "type",
    "title",
    "description",
    "resource",
    "tags",
    "timestamp",
    "status",
    "generated",
    "verified",
    "stale_after",
    "sources",
    "usage_window",
    "superseded_by",
];

pub fn validate(bundle: &Bundle, config: &Config) -> Findings {
    let manifest = scan::scan(bundle);
    let profile = config.profile_for(bundle);
    let mut findings = Findings::new();
    for p in &manifest.problems {
        findings.insert(
            p.path.clone(),
            vec![Finding::error(
                format!("Scan error ({}): {}", p.kind, p.message),
                None,
                None,
            )],
        );
    }
    for e in &manifest.concepts {
        let mut f = concept_findings(&e.frontmatter, profile, &config.taxonomy);
        f.extend(provenance_findings(&e.content));
        f.extend(attribution_findings(&e.frontmatter, &e.body));
        if !f.is_empty() {
            // Append: insert would drop a scan error already stored for this path.
            findings.entry(e.path.clone()).or_default().extend(f);
        }
    }
    for (path, f) in index_drift(bundle, &manifest, profile, &config.taxonomy) {
        findings.entry(path).or_default().extend(f);
    }
    for (path, f) in log_findings(bundle) {
        findings.entry(path).or_default().extend(f);
    }
    findings
}

pub fn to_json(findings: &Findings) -> Value {
    let map: Map<String, Value> = findings
        .iter()
        .map(|(p, f)| {
            (
                crate::paths::display(p),
                Value::Array(f.iter().map(Finding::to_json).collect()),
            )
        })
        .collect();
    Value::Object(map)
}

/// Base OKF rules, plus the profile's taxonomy and field lists when it has one.
pub fn concept_findings(
    fm: &Frontmatter,
    profile: Option<&Profile>,
    project: &Taxonomy,
) -> Vec<Finding> {
    let mut out = Vec::new();
    let ty = match fm.get("type") {
        None | Some(Value::Null) => {
            out.push(Finding::error(
                "Missing required frontmatter field: type",
                Some("type".into()),
                None,
            ));
            None
        }
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        Some(_) => {
            out.push(Finding::error(
                "Frontmatter field 'type' must be a non-empty string",
                Some("type".into()),
                None,
            ));
            None
        }
    };
    let Some(profile) = profile else { return out };
    if let Some(ty) = ty {
        out.extend(taxonomy_finding(ty, &profile.taxonomy, project));
    }
    let type_fields = ty.and_then(|t| profile.type_fields.get(t));
    let mut required: Vec<&String> = profile.required_frontmatter.iter().collect();
    let mut defined: HashSet<&str> = STANDARD_FIELDS.into_iter().collect();
    defined.extend(
        profile
            .required_frontmatter
            .iter()
            .chain(&profile.optional_frontmatter)
            .map(String::as_str),
    );
    if let Some(tf) = type_fields {
        for f in &tf.required_frontmatter {
            if !required.contains(&f) {
                required.push(f);
            }
        }
        defined.extend(
            tf.required_frontmatter
                .iter()
                .chain(&tf.optional_frontmatter)
                .map(String::as_str),
        );
    }
    for field in required.into_iter().filter(|f| *f != "type") {
        match fm.get(field) {
            None | Some(Value::Null) => out.push(Finding::error(
                format!("Missing required frontmatter field: {field}"),
                Some(field.clone()),
                None,
            )),
            Some(Value::String(s)) if s.trim().is_empty() => out.push(Finding::error(
                format!("Required frontmatter field '{field}' must be a non-empty string"),
                Some(field.clone()),
                None,
            )),
            _ => {}
        }
    }
    for key in fm
        .keys()
        .filter(|k| !k.starts_with("x-") && !defined.contains(k.as_str()))
    {
        out.push(Finding::warning(
            format!("Unknown frontmatter field: {key}"),
            Some(key.clone()),
            None,
        ));
    }
    out
}

fn taxonomy_finding(ty: &str, own: &Taxonomy, project: &Taxonomy) -> Option<Finding> {
    let pick =
        |a: &'_ [String], b: &'_ [String]| if a.is_empty() { b.to_vec() } else { a.to_vec() };
    let allowed = pick(&own.allowed_types, &project.allowed_types);
    let known = pick(&own.known_types, &project.known_types);
    if !allowed.is_empty() {
        return (!allowed.iter().any(|t| t == ty)).then(|| {
            Finding::error(
                format!("Concept type '{ty}' is not allowed by this profile"),
                Some("type".into()),
                None,
            )
        });
    }
    (!known.is_empty() && !known.iter().any(|t| t == ty)).then(|| {
        Finding::warning(
            format!("Concept type '{ty}' is not recognized as a known type"),
            Some("type".into()),
            None,
        )
    })
}

static TOP_LEVEL_KEY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^([A-Za-z_][\w-]*)\s*:").unwrap());
static SCHEMED_ACTOR: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[^\s:]+:\S+$").unwrap());
static ACTOR: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:(?:[^\s/:]+/[^\s/:]+)|(?:human:\S+)|(?:process:\S+))$").unwrap()
});
static DATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(\d{4})-(\d{2})-(\d{2})$").unwrap());
static DATETIME: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(\d{4})-(\d{2})-(\d{2})[T ](\d{2}):(\d{2})(?::(\d{2})(?:\.\d+)?)?(?:Z|[+-](\d{2}):?(\d{2}))$").unwrap()
});

fn valid_date(y: &str, m: &str, d: &str) -> bool {
    let (Ok(y), Ok(m), Ok(d)) = (y.parse::<u32>(), m.parse::<u32>(), d.parse::<u32>()) else {
        return false;
    };
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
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

/// A date (start of that UTC day) or an offset-aware ISO 8601 datetime.
fn timestamp_problem(value: &Value, field: &str) -> Option<String> {
    let ok = match value {
        Value::String(s) => {
            if let Some(c) = DATE.captures(s) {
                valid_date(&c[1], &c[2], &c[3])
            } else if let Some(c) = DATETIME.captures(s) {
                valid_date(&c[1], &c[2], &c[3])
                    && c[4].parse::<u32>().is_ok_and(|h| h < 24)
                    && c[5].parse::<u32>().is_ok_and(|m| m < 60)
                    && c.get(6).is_none_or(|s| s.as_str() < "60")
                    && c.get(7).is_none_or(|h| h.as_str() < "24")
                    && c.get(8).is_none_or(|m| m.as_str() < "60")
            } else {
                false
            }
        }
        _ => false,
    };
    (!ok).then(|| {
        format!(
            "{field} must be a date (YYYY-MM-DD) or an offset-aware ISO 8601 datetime: {}",
            py_repr(value)
        )
    })
}

fn absent(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => true,
        Some(Value::String(s)) => s.is_empty(),
        Some(Value::Array(a)) => a.is_empty(),
        _ => false,
    }
}

fn actor_finding(
    value: Option<&Value>,
    field: &str,
    error_field: &str,
    line: Option<usize>,
) -> Option<Finding> {
    match value {
        Some(Value::String(s)) if SCHEMED_ACTOR.is_match(s) || ACTOR.is_match(s) => None,
        Some(Value::String(s)) => Some(Finding::warning(
            format!(
                "{field} does not use the scheme:id or <producer>/<version> convention: {}",
                doc::repr_str(s)
            ),
            Some(field.into()),
            line,
        )),
        other => Some(Finding::error(
            format!(
                "{field} must be a string: {}",
                other.map(py_repr).unwrap_or_else(|| "None".into())
            ),
            Some(error_field.into()),
            line,
        )),
    }
}

/// OKF §5 provenance, trust and lifecycle field shapes.
pub fn provenance_findings(content: &str) -> Vec<Finding> {
    let fm = match doc::parse(content) {
        Ok(d) => d.frontmatter,
        Err(e) => {
            return vec![Finding::error(
                format!("could not parse frontmatter for v0.2 shape check: {e}"),
                Some("frontmatter".into()),
                None,
            )];
        }
    };
    let mut lines = BTreeMap::new();
    let mut it = content.lines();
    if it.next() == Some("---") {
        for (i, l) in it.enumerate() {
            if l == "---" {
                break;
            }
            if let Some(c) = TOP_LEVEL_KEY.captures(l) {
                lines.entry(c[1].to_string()).or_insert(i + 2);
            }
        }
    }
    let line = |k: &str| lines.get(k).copied();
    let mut out = Vec::new();

    if let Some(sources) = fm.get("sources") {
        let l = line("sources");
        let list = match sources {
            Value::Object(_) => vec![sources.clone()],
            Value::Array(a) => a.clone(),
            other => {
                out.push(Finding::error(
                    format!(
                        "Existing 'sources' frontmatter must be a list, got {}",
                        py_repr(other)
                    ),
                    Some("sources".into()),
                    l,
                ));
                vec![]
            }
        };
        for entry in &list {
            let problem = match entry {
                Value::Object(m) => match (m.get("resource"), m.get("id")) {
                    (Some(Value::String(r)), _) if r.is_empty() => {
                        Some("must have a non-empty string 'resource'")
                    }
                    (Some(Value::String(_)), None | Some(Value::Null)) => None,
                    (Some(Value::String(_)), Some(Value::String(id))) if !id.is_empty() => None,
                    (Some(Value::String(_)), _) => {
                        Some("'id' must be a non-empty string when present")
                    }
                    _ => Some("must have a non-empty string 'resource'"),
                },
                _ => Some("must be a mapping"),
            };
            if let Some(p) = problem {
                out.push(Finding::error(
                    format!("Existing sources entry {p}: {}", py_repr(entry)),
                    Some("sources".into()),
                    l,
                ));
            }
        }
    }

    if let Some(generated) = fm.get("generated") {
        let l = line("generated");
        match generated {
            Value::Object(g) => {
                out.extend(actor_finding(
                    g.get("by"),
                    "generated.by",
                    "generated.by",
                    l,
                ));
                if absent(g.get("at")) {
                    out.push(Finding::warning(
                        "generated.at is absent; only generated.by is required (OKF v0.3 §5.2). When at is present it must be a date or an offset-aware ISO 8601 datetime",
                        Some("generated.at".into()),
                        l,
                    ));
                } else if let Some(p) = timestamp_problem(&g["at"], "generated.at") {
                    out.push(Finding::error(p, Some("generated.at".into()), l));
                }
            }
            other => out.push(Finding::error(
                format!(
                    "generated must be a mapping (OKF v0.2 §5.2): {}",
                    py_repr(other)
                ),
                Some("generated".into()),
                l,
            )),
        }
    }

    if let Some(verified) = fm.get("verified") {
        let l = line("verified");
        let events = match verified {
            Value::Object(_) => vec![verified.clone()],
            Value::Array(a) => a.clone(),
            other => {
                out.push(Finding::error(
                    format!(
                        "Existing 'verified' frontmatter must be a mapping or list, got {}",
                        py_repr(other)
                    ),
                    Some("verified".into()),
                    l,
                ));
                vec![]
            }
        };
        for ev in &events {
            let Value::Object(ev) = ev else {
                out.push(Finding::error(
                    format!("Existing verified entry must be a mapping: {}", py_repr(ev)),
                    Some("verified".into()),
                    l,
                ));
                continue;
            };
            let (by_absent, at_absent) = (absent(ev.get("by")), absent(ev.get("at")));
            if by_absent || at_absent {
                out.push(Finding::warning(
                    "verification event requires both 'by' and 'at' (OKF v0.3 §5.2); an event missing either is ignored",
                    Some("verified".into()),
                    l,
                ));
            }
            if !by_absent {
                out.extend(actor_finding(ev.get("by"), "verified.by", "verified", l));
            }
            if !at_absent
                && let Some(p) = timestamp_problem(&ev["at"], "Existing verified entry 'at'")
            {
                out.push(Finding::error(p, Some("verified".into()), l));
            }
        }
    }

    if let Some(status) = fm.get("status").filter(|s| !absent(Some(s))) {
        let l = line("status");
        match status {
            Value::String(s) if ["draft", "stable", "deprecated"].contains(&s.as_str()) => {}
            Value::String(s) => out.push(Finding::warning(
                format!("Unknown status: {}", doc::repr_str(s)),
                Some("status".into()),
                l,
            )),
            other => out.push(Finding::error(
                format!("status must be a string: {}", py_repr(other)),
                Some("status".into()),
                l,
            )),
        }
    }

    if let Some(stale) = fm.get("stale_after")
        && let Some(p) = timestamp_problem(stale, "stale_after")
    {
        out.push(Finding::error(
            p,
            Some("stale_after".into()),
            line("stale_after"),
        ));
    }
    out
}

/// Footnote labels joined against `sources[].id`.
pub fn attribution_findings(fm: &Frontmatter, body: &str) -> Vec<Finding> {
    let sources = match fm.get("sources") {
        Some(v @ Value::Object(_)) => vec![v.clone()],
        Some(Value::Array(a)) => a.clone(),
        _ => vec![],
    };
    let mut ids: Vec<String> = Vec::new();
    for s in &sources {
        if let Some(Value::String(id)) = s.get("id")
            && !id.trim().is_empty()
            && !ids.contains(id)
        {
            ids.push(id.clone());
        }
    }
    let notes = md::footnotes(body);
    let mut out = Vec::new();
    let mut referenced = BTreeSet::new();
    for n in &notes {
        referenced.insert(n.label.as_str());
        if !ids.contains(&n.label) {
            out.push(Finding::warning(
                format!("Footnote label '{}' has no matching sources[].id", n.label),
                Some(n.label.clone()),
                Some(n.line),
            ));
        }
    }
    for id in ids.iter().filter(|id| !referenced.contains(id.as_str())) {
        out.push(Finding::warning(
            format!("sources[].id '{id}' is not referenced by any footnote"),
            Some(id.clone()),
            None,
        ));
    }
    out
}

/// Directory metadata: taxonomy only; `_`-prefixed system types are exempt.
pub fn meta_findings(
    m: &Frontmatter,
    profile: Option<&Profile>,
    project: &Taxonomy,
) -> Vec<Finding> {
    match (
        profile,
        m.get("type").and_then(Value::as_str).map(str::trim),
    ) {
        (Some(p), Some(t)) if !t.is_empty() && !t.starts_with('_') => {
            taxonomy_finding(t, &p.taxonomy, project)
                .into_iter()
                .collect()
        }
        _ => vec![],
    }
}

fn index_drift(
    bundle: &Bundle,
    manifest: &Manifest,
    profile: Option<&Profile>,
    project: &Taxonomy,
) -> Findings {
    let root = &bundle.bundle_root;
    let mut out = Findings::new();
    let validate_meta = |m: &Frontmatter| meta_findings(m, profile, project);
    for dir in index::concept_directories(manifest, root) {
        let path = dir.join("index.md");
        if !path.is_file() {
            continue;
        }
        let (entries, subdirs) = index::entries_for_directory(&dir, manifest);
        let generated = index::generate(
            &dir,
            &entries,
            &subdirs,
            &bundle.directory_metadata_file,
            &validate_meta,
        );
        let drift = match std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|c| doc::parse(&c))
        {
            Ok(d) => index::diff(&generated.body, &index::parse(&d.body)),
            Err(e) => vec![Finding::warning(
                format!("could not parse index.md for drift check: {e}"),
                None,
                None,
            )],
        };
        if !drift.is_empty() {
            out.insert(path, drift);
        }
    }
    out
}

fn log_findings(bundle: &Bundle) -> Findings {
    let root = &bundle.bundle_root;
    let mut out = Findings::new();
    if !root.is_dir() {
        return out;
    }
    for path in scan::included_paths(root, bundle) {
        if path.file_name().is_none_or(|n| n != "log.md") {
            continue;
        }
        let f = match std::fs::read_to_string(&path) {
            Ok(c) => log_conformance(&c),
            Err(e) => vec![Finding::error(
                format!("could not read log.md: {e}"),
                None,
                None,
            )],
        };
        if !f.is_empty() {
            out.insert(path, f);
        }
    }
    out
}

/// A leading `---` is frontmatter unless a heading follows it (a thematic
/// break), as okf-core's `_log_frontmatter_problem` decides.
fn log_has_frontmatter(lines: &[&str]) -> bool {
    static ATX: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^ {0,3}#{1,6}(?:[ \t]|$)").unwrap());
    static SETEXT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^=+$").unwrap());
    if lines.first() != Some(&"---") {
        return false;
    }
    let closer = lines
        .iter()
        .skip(1)
        .position(|l| *l == "---")
        .map(|i| i + 1);
    if closer.is_some_and(|c| lines[1..c].iter().any(|l| TOP_LEVEL_KEY.is_match(l))) {
        return true;
    }
    let Some((i, line)) = lines
        .iter()
        .enumerate()
        .skip(1)
        .find(|(_, l)| !l.trim().is_empty())
    else {
        return false;
    };
    let setext = lines[i + 1..]
        .iter()
        .find(|l| !l.trim().is_empty())
        .is_some_and(|l| SETEXT.is_match(l.trim()));
    !(ATX.is_match(line) || setext) && (closer.is_some() || TOP_LEVEL_KEY.is_match(line))
}

/// OKF §9: no frontmatter, ISO date `##` headings, newest first.
pub fn log_conformance(content: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let lines: Vec<&str> = content.lines().collect();
    if log_has_frontmatter(&lines) {
        out.push(Finding::error(
            "log.md has no frontmatter",
            Some("frontmatter".into()),
            Some(1),
        ));
    }
    let body = doc::split_frontmatter(content)
        .map(|(_, b)| b)
        .unwrap_or(content);
    let offset = content.len() - body.len();
    let line_offset = content[..offset].matches('\n').count();
    let mut previous: Option<String> = None;
    for h in md::top_level_headings(body)
        .into_iter()
        .filter(|h| h.level == 2)
    {
        let line = Some(h.line + line_offset);
        let problem = if h.text.is_empty() {
            Some("empty heading".to_string())
        } else if let Some(c) = DATE.captures(&h.text) {
            (!valid_date(&c[1], &c[2], &c[3]))
                .then(|| format!("{} is not a valid calendar date", doc::repr_str(&h.text)))
        } else {
            Some(format!(
                "{} is not ISO 8601 YYYY-MM-DD form",
                doc::repr_str(&h.text)
            ))
        };
        if let Some(p) = problem {
            out.push(Finding::error(
                format!("skipped malformed date heading: {p}"),
                Some(h.text.clone()),
                line,
            ));
            continue;
        }
        if let Some(prev) = &previous
            && *prev <= h.text
        {
            out.push(Finding::error(
                format!("date headings {prev} then {} are not newest-first", h.text),
                Some(h.text.clone()),
                None,
            ));
        }
        previous = Some(h.text);
    }
    out
}

pub fn summary(bundle: &str, findings: &Findings) -> (String, bool) {
    let all = findings.values().flatten();
    let errors = all.clone().filter(|f| f.severity == "error").count();
    let warnings = all.filter(|f| f.severity == "warning").count();
    (
        format!("Validated bundle '{bundle}': {errors} errors, {warnings} warnings"),
        errors > 0,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn log_checks() {
        let f =
            log_conformance("# Log\n\n## 2026-01-02\n\n* a\n\n## 2026-01-03\n\n* b\n\n## Jan\n");
        assert_eq!(f.len(), 2);
        assert!(f[0].message.contains("not newest-first"));
        assert_eq!(f[1].line, Some(11));
        assert_eq!(
            log_conformance("---\ntitle: x\n---\n# Log\n")[0]
                .field
                .as_deref(),
            Some("frontmatter")
        );
    }

    #[test]
    fn provenance_shapes() {
        let f = provenance_findings(
            "---\ntype: c\nstatus: odd\ngenerated:\n  by: someone\n  at: 2026-01-01T00:00:00\nstale_after: 2026-02-30\n---\n",
        );
        let msgs: Vec<_> = f
            .iter()
            .map(|f| (f.severity, f.field.clone().unwrap(), f.line))
            .collect();
        assert_eq!(
            msgs,
            vec![
                ("warning", "generated.by".into(), Some(4)),
                ("error", "generated.at".into(), Some(4)),
                ("warning", "status".into(), Some(3)),
                ("error", "stale_after".into(), Some(7)),
            ]
        );
        assert!(
            provenance_findings(
                "---\ngenerated:\n  by: human:r\n  at: 2026-01-01T00:00:00Z\n---\n"
            )
            .is_empty()
        );
    }

    #[test]
    fn attribution_join() {
        let fm: Frontmatter = serde_json::from_str(
            r#"{"sources":[{"id":"a","resource":"x"},{"id":"b","resource":"y"}]}"#,
        )
        .unwrap();
        let f = attribution_findings(&fm, "text[^a] and [^c]\n\n[^a]: note\n");
        let labels: Vec<_> = f.iter().map(|f| f.field.clone().unwrap()).collect();
        assert_eq!(labels, vec!["c", "b"]);
    }

    #[test]
    fn log_frontmatter_forms() {
        let fm = |s: &str| log_has_frontmatter(&s.lines().collect::<Vec<_>>());
        assert!(fm("---\n---\n\n## 2026-01-01\n"));
        assert!(fm("---\ntitle: x\n---\n"));
        assert!(fm("---\ntitle: x\n"));
        assert!(!fm("---\n## 2026-01-01\n---\n"));
        assert!(!fm("---\nLog\n===\n---\n"));
        assert!(!fm("# Log\n---\n"));
    }

    #[test]
    fn timestamp_ranges() {
        let bad = |v: &str| timestamp_problem(&Value::String(v.into()), "t").is_some();
        assert!(!bad("2026-01-01T10:00:59+23:59"));
        assert!(!bad("2026-01-01T10:00Z"));
        assert!(bad("2026-01-01T10:00:99+00:00"));
        assert!(bad("2026-01-01T10:00:00+99:00"));
        assert!(bad("2026-01-01T10:00:00+00:60"));
    }
}
