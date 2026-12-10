//! `context`: a deterministic context pack from seed concepts.

use std::collections::{HashMap, HashSet};

use serde_json::{Value, json};

use crate::config::Bundle;
use crate::doc;
use crate::graph::Graph;
use crate::paths::display;

#[derive(Clone, Copy, PartialEq)]
pub enum Direction {
    Outbound,
    Inbound,
    Both,
}

/// Returns the JSON document, the stderr summary, and whether there were problems.
pub fn command(
    bundle: &Bundle,
    graph: &Graph,
    seeds: &[String],
    depth: u64,
    direction: Direction,
    budget: Option<u64>,
) -> (Value, String, bool) {
    let mut problems = Vec::new();
    let mut valid: Vec<&str> = Vec::new();
    let mut seen = HashSet::new();
    for seed in seeds {
        if !seen.insert(seed.as_str()) {
            continue;
        }
        if graph.contains(seed) {
            valid.push(seed);
        } else {
            problems.push(json!({
                "kind": "unknown-seed",
                "message": format!("Seed concept {} is not in the bundle", doc::repr_str(seed)),
                "concept_id": seed,
                "path": null,
            }));
        }
    }

    let mut outbound: HashMap<&str, Vec<&str>> = HashMap::new();
    let mut inbound: HashMap<&str, Vec<&str>> = HashMap::new();
    for l in &graph.links {
        if let Some(t) = &l.target_concept_id {
            outbound.entry(&l.source_concept_id).or_default().push(t);
            inbound.entry(t).or_default().push(&l.source_concept_id);
        }
    }

    // concept -> (distance, reason); seeds keep input order, the rest sort by (distance, id).
    let mut found: HashMap<&str, (u64, &str)> = valid.iter().map(|s| (*s, (0, "seed"))).collect();
    let mut order: Vec<(u64, &str)> = Vec::new();
    let mut frontier = valid.clone();
    for d in 1..=depth {
        let mut next = Vec::new();
        for current in &frontier {
            let mut sources: Vec<(Option<&Vec<&str>>, &'static str)> = Vec::new();
            if direction != Direction::Inbound {
                sources.push((outbound.get(current), "outbound-link"));
            }
            if direction != Direction::Outbound {
                sources.push((inbound.get(current), "backlink"));
            }
            for (ids, reason) in sources {
                for id in ids.into_iter().flatten() {
                    if !found.contains_key(id) {
                        found.insert(id, (d, reason));
                        next.push(*id);
                    }
                }
            }
        }
        next.sort();
        order.extend(next.iter().map(|id| (d, *id)));
        frontier = next;
    }
    order.sort();
    let ordered: Vec<&str> = valid
        .iter()
        .copied()
        .chain(order.into_iter().map(|(_, id)| id))
        .collect();

    let mut entries = Vec::new();
    let mut omitted = Vec::new();
    let mut total = 0u64;
    let mut exhausted = false;
    for id in ordered {
        let (distance, reason) = found[id];
        let entry = graph.manifest.get(id).expect("concept in graph");
        let chars = entry.content.chars().count() as u64;
        if exhausted || budget.is_some_and(|b| total + chars > b) {
            exhausted = true;
            omitted.push(id);
            continue;
        }
        total += chars;
        entries.push(json!({
            "concept_id": id,
            "path": display(&entry.path),
            "title": doc::inline_field(&entry.frontmatter, "title"),
            "selection_reason": reason,
            "graph_distance": distance,
            "char_count": chars,
            "content": entry.content,
        }));
    }

    let summary = format!(
        "Built context pack for bundle '{}': {} entries, {} omitted, {} problems",
        bundle.name,
        entries.len(),
        omitted.len(),
        problems.len()
    );
    let has_problems = !problems.is_empty();
    let out = json!({
        "bundle": bundle.name,
        "seeds": valid,
        "entries": entries,
        "omitted_concept_ids": omitted,
        "problems": problems,
        "cache_problems": crate::cache::problems(bundle),
    });
    (out, summary, has_problems)
}
