//! The concept link graph: resolved and broken links, PageRank, traversal.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::config::{Bundle, parse_okf_version};
use crate::doc;
use crate::md;
use crate::paths::{display, rel_posix, resolve};
use crate::scan::{self, Entry, Manifest};

#[derive(Debug, Clone)]
pub struct ConceptLink {
    pub source_concept_id: String,
    pub source_path: PathBuf,
    pub text: String,
    pub target: String,
    pub title: Option<String>,
    pub target_path: PathBuf,
    pub target_concept_id: Option<String>,
}

impl ConceptLink {
    pub fn to_json(&self) -> Value {
        serde_json::json!({
            "source_concept_id": self.source_concept_id,
            "source_path": display(&self.source_path),
            "text": self.text,
            "target": self.target,
            "title": self.title,
            "target_path": display(&self.target_path),
            "target_concept_id": self.target_concept_id,
        })
    }

    fn sort_key(&self) -> [String; 7] {
        [
            self.source_concept_id.clone(),
            display(&self.target_path),
            self.target_concept_id.clone().unwrap_or_default(),
            self.target.clone(),
            display(&self.source_path),
            self.text.clone(),
            self.title.clone().unwrap_or_default(),
        ]
    }
}

pub struct Graph {
    pub manifest: Manifest,
    pub links: Vec<ConceptLink>,
    pub broken_links: Vec<ConceptLink>,
}

impl Graph {
    pub fn problems_json(&self) -> Vec<Value> {
        self.manifest
            .problems
            .iter()
            .map(|p| {
                serde_json::json!({
                    "concept_id": "",
                    "path": display(&p.path),
                    "kind": p.kind,
                    "message": p.message,
                })
            })
            .collect()
    }

    pub fn contains(&self, concept_id: &str) -> bool {
        self.manifest.get(concept_id).is_some()
    }

    /// Concept IDs within `depth` undirected hops of `concept_id`, sorted.
    pub fn neighborhood(&self, concept_id: &str, depth: u64) -> Vec<String> {
        let mut adj: HashMap<&str, BTreeSet<&str>> = HashMap::new();
        for l in &self.links {
            if let Some(t) = &l.target_concept_id {
                adj.entry(&l.source_concept_id).or_default().insert(t);
                adj.entry(t).or_default().insert(&l.source_concept_id);
            }
        }
        let mut seen: BTreeSet<&str> = BTreeSet::from([concept_id]);
        let mut queue = VecDeque::from([(concept_id, 0)]);
        while let Some((current, d)) = queue.pop_front() {
            if d == depth {
                continue;
            }
            for next in adj.get(current).into_iter().flatten() {
                if seen.insert(next) {
                    queue.push_back((next, d + 1));
                }
            }
        }
        seen.into_iter().map(String::from).collect()
    }
}

pub fn build(bundle: &Bundle) -> Graph {
    build_from(bundle, scan::scan(bundle))
}

pub fn build_from(bundle: &Bundle, manifest: Manifest) -> Graph {
    let okf_version = declared_okf_version(bundle);
    let ids: HashSet<&str> = manifest
        .concepts
        .iter()
        .map(|e| e.concept_id.as_str())
        .collect();
    let mut links = Vec::new();
    let mut broken = Vec::new();
    for entry in &manifest.concepts {
        for link in entry_links(bundle, entry, okf_version) {
            if is_reserved_in_root(&link.target_path, bundle) {
                continue;
            }
            if link
                .target_concept_id
                .as_deref()
                .is_some_and(|id| ids.contains(id))
            {
                links.push(link);
            } else {
                broken.push(link);
            }
        }
    }
    links.sort_by_key(ConceptLink::sort_key);
    broken.sort_by_key(ConceptLink::sort_key);
    Graph {
        manifest,
        links,
        broken_links: broken,
    }
}

fn is_reserved_in_root(path: &Path, bundle: &Bundle) -> bool {
    scan::is_reserved(path, bundle) && path.starts_with(&bundle.bundle_root)
}

/// The root `index.md` `okf_version` declaration, if valid.
pub fn declared_okf_version(bundle: &Bundle) -> Option<(u32, u32)> {
    let text = std::fs::read_to_string(bundle.bundle_root.join("index.md")).ok()?;
    let document = doc::parse(&text).ok()?;
    parse_okf_version(document.frontmatter.get("okf_version")?.as_str()?).ok()
}

/// Body links, then path-field references not already linked.
pub fn entry_links(
    bundle: &Bundle,
    entry: &Entry,
    okf_version: Option<(u32, u32)>,
) -> Vec<ConceptLink> {
    let mut out: Vec<ConceptLink> = md::links(&entry.body)
        .into_iter()
        .filter_map(|l| resolve_link(bundle, entry, l, okf_version))
        .collect();
    let mut seen: HashSet<String> = out.iter().map(|l| l.target.clone()).collect();
    for reference in path_field_references(&entry.frontmatter) {
        if !seen.insert(reference.clone()) {
            continue;
        }
        let link = md::Link {
            text: String::new(),
            target: reference,
            title: None,
        };
        out.extend(resolve_link(bundle, entry, link, okf_version));
    }
    out
}

/// Split a URL into (has scheme or netloc, path) like `urllib.parse.urlsplit`.
fn url_path(url: &str) -> Option<&str> {
    if let Some((scheme, _)) = url.split_once(':') {
        let mut chars = scheme.chars();
        let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c));
        if valid {
            return None;
        }
    }
    if url.starts_with("//") {
        return None;
    }
    let end = url.find(['?', '#']).unwrap_or(url.len());
    Some(&url[..end])
}

pub fn resolve_link(
    bundle: &Bundle,
    source: &Entry,
    link: md::Link,
    okf_version: Option<(u32, u32)>,
) -> Option<ConceptLink> {
    let target = link.target.trim();
    let raw_path = url_path(target).filter(|p| !p.is_empty())?;
    let segments: Vec<String> = raw_path.split('/').map(md::unquote).collect();
    if segments.iter().any(|s| s.contains('/') || s.contains('\0')) {
        return None;
    }
    let path = segments.join("/");
    if !path.ends_with(".md") {
        return None;
    }
    let target_path = resolve_okf_path(&path, &source.path, &bundle.bundle_root, okf_version);
    let target_concept_id = concept_id_for(&target_path, bundle);
    Some(ConceptLink {
        source_concept_id: source.concept_id.clone(),
        source_path: source.path.clone(),
        text: link.text,
        target: link.target,
        title: link.title,
        target_path,
        target_concept_id,
    })
}

pub fn resolve_okf_path(
    reference: &str,
    containing: &Path,
    root: &Path,
    okf_version: Option<(u32, u32)>,
) -> PathBuf {
    if let Some(stripped) = reference.strip_prefix('/') {
        return resolve(&root.join(stripped.trim_start_matches('/')));
    }
    let relative = resolve(&containing.parent().unwrap_or(root).join(reference));
    if okf_version.is_none_or(|v| v <= (0, 2)) && !relative.exists() {
        let rooted = resolve(&root.join(reference));
        if rooted.exists() {
            return rooted;
        }
    }
    relative
}

pub fn concept_id_for(path: &Path, bundle: &Bundle) -> Option<String> {
    if scan::is_reserved(path, bundle) || path.extension().is_none_or(|e| e != "md") {
        return None;
    }
    let rel = rel_posix(path, &bundle.bundle_root)?;
    Some(rel.strip_suffix(".md")?.to_string())
}

fn path_field_references(fm: &doc::Frontmatter) -> Vec<String> {
    let mut values: Vec<&Value> = ["resource", "superseded_by", "computation"]
        .iter()
        .filter_map(|k| fm.get(*k))
        .collect();
    for key in ["executor", "attester"] {
        if let Some(r) = fm.get(key).and_then(|v| v.get("resource")) {
            values.push(r);
        }
    }
    match fm.get("sources") {
        Some(Value::Array(items)) => values.extend(items.iter().filter_map(|s| s.get("resource"))),
        Some(obj @ Value::Object(_)) => values.extend(obj.get("resource")),
        _ => {}
    }
    values
        .into_iter()
        .filter_map(concept_path_reference)
        .collect()
}

fn concept_path_reference(value: &Value) -> Option<String> {
    let reference = value.as_str()?.trim();
    let path = url_path(reference).filter(|p| !p.is_empty())?;
    if path.contains(' ') && !path.ends_with(".md") {
        return None;
    }
    // This covers "/", "./" and "../" prefixes too, which all contain '/'.
    (path.ends_with(".md") || path.contains('/')).then(|| reference.to_string())
}

/// PageRank with damping 0.85, dangling mass spread evenly.
pub fn pagerank(nodes: &BTreeSet<String>, edges: &[(String, String)]) -> BTreeMap<String, f64> {
    const D: f64 = 0.85;
    let n = nodes.len();
    if n == 0 {
        return BTreeMap::new();
    }
    let nf = n as f64;
    let mut out_links: BTreeMap<&str, Vec<&str>> =
        nodes.iter().map(|k| (k.as_str(), vec![])).collect();
    let mut in_links: BTreeMap<&str, Vec<&str>> = out_links.clone();
    for (s, t) in edges {
        if nodes.contains(s) && nodes.contains(t) {
            out_links.get_mut(s.as_str()).unwrap().push(t);
            in_links.get_mut(t.as_str()).unwrap().push(s);
        }
    }
    for v in in_links.values_mut() {
        v.sort();
    }
    let sinks: Vec<&str> = out_links
        .iter()
        .filter(|(_, v)| v.is_empty())
        .map(|(k, _)| *k)
        .collect();
    let mut pr: BTreeMap<&str, f64> = nodes.iter().map(|k| (k.as_str(), 1.0 / nf)).collect();
    for _ in 0..100 {
        let sink_sum: f64 = sinks.iter().map(|s| pr[s]).sum();
        let next: BTreeMap<&str, f64> = in_links
            .iter()
            .map(|(node, ins)| {
                let mut rank: f64 = ins.iter().map(|s| pr[s] / out_links[s].len() as f64).sum();
                rank += sink_sum / nf;
                (*node, (1.0 - D) / nf + D * rank)
            })
            .collect();
        let err: f64 = next.iter().map(|(k, v)| (v - pr[k]).abs()).sum();
        pr = next;
        if err < 1e-6 {
            break;
        }
    }
    pr.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One link, a -> b, and an isolated g: a and g get rank r, b gets
    /// r + 0.85r, and the three sum to 1, so r = 1/3.85.
    #[test]
    fn pagerank_solves_the_rank_equation() {
        let nodes: BTreeSet<String> = ["notes/alpha", "notes/beta", "notes/gamma"]
            .map(String::from)
            .into();
        let pr = pagerank(&nodes, &[("notes/alpha".into(), "notes/beta".into())]);
        assert!((pr["notes/alpha"] - 1.0 / 3.85).abs() < 1e-6);
        assert!((pr["notes/beta"] - 1.85 / 3.85).abs() < 1e-6);
    }

    #[test]
    fn url_path_skips_external() {
        assert_eq!(url_path("https://x/y.md"), None);
        assert_eq!(url_path("//host/y.md"), None);
        assert_eq!(url_path("a/b.md#frag"), Some("a/b.md"));
        assert_eq!(url_path("../b.md?x"), Some("../b.md"));
    }
}
