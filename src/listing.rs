//! `list-concepts`: valid concepts as seed candidates.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value, json};

use crate::config::Bundle;
use crate::doc;
use crate::graph::{self, Graph};
use crate::paths::display;
use crate::scan::{Entry, Manifest};

pub struct Concept<'a> {
    pub entry: &'a Entry,
    pub r#type: String,
    pub title: Option<String>,
    pub description: Option<String>,
    pub fields: Map<String, Value>,
}

pub struct Listing<'a> {
    pub concepts: Vec<Concept<'a>>,
    pub problems: Vec<Value>,
}

pub fn problem(concept_id: &str, path: &str, kind: &str, message: &str) -> Value {
    json!({"concept_id": concept_id, "path": path, "kind": kind, "message": message})
}

pub fn list<'a>(bundle: &Bundle, manifest: &'a Manifest) -> Listing<'a> {
    let mut problems: Vec<(String, String, String, Value)> = manifest
        .problems
        .iter()
        .map(|p| {
            let path = display(&p.path);
            (
                path.clone(),
                p.kind.to_string(),
                String::new(),
                problem("", &path, p.kind, &p.message),
            )
        })
        .collect();
    let mut concepts = Vec::new();
    for entry in &manifest.concepts {
        let Some(ty) = doc::concept_type(&entry.frontmatter) else {
            let got = entry
                .frontmatter
                .get("type")
                .map(doc::py_repr)
                .unwrap_or_else(|| "None".into());
            let path = display(&entry.path);
            let message = format!("'type' frontmatter must be a non-empty string, got {got}");
            problems.push((
                path.clone(),
                "missing-type".into(),
                entry.concept_id.clone(),
                problem(&entry.concept_id, &path, "missing-type", &message),
            ));
            continue;
        };
        let fields = bundle
            .listing_fields
            .iter()
            .filter_map(|f| entry.frontmatter.get(f).map(|v| (f.clone(), v.clone())))
            .collect();
        concepts.push(Concept {
            entry,
            r#type: ty.to_string(),
            title: doc::inline_field(&entry.frontmatter, "title"),
            description: doc::inline_field(&entry.frontmatter, "description"),
            fields,
        });
    }
    problems.sort_by(|a, b| (&a.0, &a.1, &a.2).cmp(&(&b.0, &b.1, &b.2)));
    Listing {
        concepts,
        problems: problems.into_iter().map(|p| p.3).collect(),
    }
}

/// The `list-concepts` JSON document and its stderr summary.
pub fn command(
    bundle: &Bundle,
    graph: Option<&Graph>,
    manifest: &Manifest,
    with_content: bool,
) -> (Value, String) {
    let listing = list(bundle, manifest);
    let mut outbound: BTreeMap<&str, u64> = BTreeMap::new();
    let mut inbound: BTreeMap<&str, u64> = BTreeMap::new();
    let mut ranks = BTreeMap::new();
    if let Some(g) = graph {
        for l in &g.links {
            *outbound.entry(&l.source_concept_id).or_default() += 1;
            if let Some(t) = &l.target_concept_id {
                *inbound.entry(t).or_default() += 1;
            }
        }
        let nodes: BTreeSet<String> = manifest
            .concepts
            .iter()
            .map(|e| e.concept_id.clone())
            .collect();
        let edges: Vec<(String, String)> = g
            .links
            .iter()
            .filter_map(|l| Some((l.source_concept_id.clone(), l.target_concept_id.clone()?)))
            .collect();
        ranks = graph::pagerank(&nodes, &edges);
    }
    let with_graph = graph.is_some();
    let count =
        |m: &BTreeMap<&str, u64>, id: &str| with_graph.then(|| m.get(id).copied().unwrap_or(0));
    let concepts: Vec<Value> = listing
        .concepts
        .iter()
        .map(|c| {
            let id = c.entry.concept_id.as_str();
            json!({
                "concept_id": id,
                "path": display(&c.entry.path),
                "type": c.r#type,
                "title": c.title,
                "description": c.description,
                "fields": c.fields,
                "frontmatter": c.entry.frontmatter,
                "outbound_link_count": count(&outbound, id),
                "inbound_link_count": count(&inbound, id),
                "pagerank": with_graph.then(|| ranks.get(id).copied()).flatten(),
                "content": with_content.then(|| c.entry.body.clone()),
            })
        })
        .collect();
    let orphans: Vec<&str> = if with_graph {
        listing
            .concepts
            .iter()
            .map(|c| c.entry.concept_id.as_str())
            .filter(|id| count(&outbound, id) == Some(0) && count(&inbound, id) == Some(0))
            .collect()
    } else {
        vec![]
    };
    let orphan_info = if with_graph {
        format!(", {} orphans", orphans.len())
    } else {
        String::new()
    };
    let summary = format!(
        "Listed bundle '{}': {} concepts, {} problems{orphan_info}",
        bundle.name,
        concepts.len(),
        listing.problems.len()
    );
    let out = json!({
        "bundle": bundle.name,
        "concepts": concepts,
        "problems": listing.problems,
        "orphans": orphans,
        "cache_problems": crate::cache::problems(bundle),
    });
    (out, summary)
}
