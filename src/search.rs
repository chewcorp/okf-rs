//! `search`: SQLite FTS5 over the bundle, ranked by bm25 like okf-core.

use rusqlite::{Connection, params};
use serde_json::{Map, Value, json};

use crate::config::Bundle;
use crate::doc;
use crate::listing::{self, Listing};
use crate::paths::{display, rel_posix};
use crate::scan;

/// Quote each `\w+` term for FTS5 and AND them together.
pub fn fts_query(query: &str) -> Option<String> {
    let re = regex::Regex::new(r"\w+").expect("static regex");
    let terms: Vec<String> = re
        .find_iter(query)
        .map(|m| format!("\"{}\"", m.as_str().replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" AND "))
}

fn fields_text(fields: &Map<String, Value>) -> String {
    fn flatten(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => {
                let mut keys: Vec<&String> = m.keys().collect();
                keys.sort();
                for k in keys {
                    out.push(k.clone());
                    flatten(&m[k], out);
                }
            }
            Value::Array(items) => items.iter().for_each(|i| flatten(i, out)),
            Value::Null => {}
            other => out.push(doc::py_str(other)),
        }
    }
    let mut out = Vec::new();
    flatten(&Value::Object(fields.clone()), &mut out);
    out.join("\n")
}

fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(
        "CREATE VIRTUAL TABLE IF NOT EXISTS concept_fts USING fts5(
            concept_id UNINDEXED, path UNINDEXED, title, description, fields, body,
            tokenize = 'unicode61');",
    )
}

/// Rebuild `concept_fts` from a fresh listing in one write transaction.
pub fn refresh_index(
    conn: &mut Connection,
    bundle: &Bundle,
    listing: &Listing,
) -> rusqlite::Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    ensure_schema(&tx)?;
    tx.execute("DELETE FROM concept_fts", [])?;
    {
        let mut insert = tx.prepare(
            "INSERT INTO concept_fts (concept_id, path, title, description, fields, body) VALUES (?,?,?,?,?,?)",
        )?;
        for c in &listing.concepts {
            insert.execute(params![
                c.entry.concept_id,
                rel_posix(&c.entry.path, &bundle.bundle_root).unwrap_or_default(),
                c.title.as_deref().unwrap_or(""),
                c.description.as_deref().unwrap_or(""),
                fields_text(&c.fields),
                c.entry.body,
            ])?;
        }
    }
    tx.commit()
}

pub fn has_index(conn: &Connection) -> bool {
    conn.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='concept_fts'")
        .and_then(|mut s| s.exists([]))
        .unwrap_or(false)
}

/// Returns `Err` for a search configuration error (exit 2).
pub fn command(
    bundle: &Bundle,
    query: &str,
    limit: u64,
    refresh: bool,
) -> Result<(Value, String), String> {
    let mut conn = crate::cache::open(bundle, "search")?;
    let manifest = refresh.then(|| scan::scan(bundle));
    let listing = manifest.as_ref().map(|m| listing::list(bundle, m));
    let problems = listing
        .as_ref()
        .map(|l| l.problems.clone())
        .unwrap_or_default();
    let indexed = match &listing {
        Some(l) => {
            refresh_index(&mut conn, bundle, l).map_err(|e| e.to_string())?;
            true
        }
        None => has_index(&conn),
    };

    let mut results = Vec::new();
    if let (true, Some(q), true) = (indexed, fts_query(query), limit > 0) {
        let mut stmt = conn
            .prepare(
                "SELECT concept_id, path, title, description, bm25(concept_fts) AS rank,
                        snippet(concept_fts, -1, '[', ']', '...', 16)
                 FROM concept_fts WHERE concept_fts MATCH ?1
                 ORDER BY rank, concept_id LIMIT ?2",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![q, limit as i64], |r| {
                let rel: String = r.get(1)?;
                let title: String = r.get(2)?;
                let description: String = r.get(3)?;
                let snippet: Option<String> = r.get(5)?;
                Ok(json!({
                    "concept_id": r.get::<_, String>(0)?,
                    "path": display(&bundle.bundle_root.join(rel)),
                    "title": (!title.is_empty()).then_some(title),
                    "description": (!description.is_empty()).then_some(description),
                    "score": r.get::<_, f64>(4)?,
                    "snippets": snippet.filter(|s| !s.is_empty()).into_iter().collect::<Vec<_>>(),
                }))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            results.push(row.map_err(|e| e.to_string())?);
        }
    }
    let summary = format!(
        "Searched bundle '{}': {} results, {} problems",
        bundle.name,
        results.len(),
        problems.len()
    );
    Ok((
        json!({"bundle": bundle.name, "query": query, "results": results, "problems": problems}),
        summary,
    ))
}

/// One concept's nearest unlinked lexical neighbours: (concept_id, rel path, score).
pub type Neighbours = Vec<(String, String, f64)>;
pub type SimilarResults = Vec<(String, Neighbours)>;

/// `similar`: up to three neighbours per ID that are not linked either way.
/// Returns `Err` for a search configuration error (exit 2).
pub fn similar(bundle: &Bundle, ids: &[String]) -> Result<(SimilarResults, Vec<Value>), String> {
    let mut conn = crate::cache::open(bundle, "search")?;
    let g = crate::graph::build(bundle);
    let listing = listing::list(bundle, &g.manifest);
    refresh_index(&mut conn, bundle, &listing).map_err(|e| e.to_string())?;
    let linked: std::collections::HashSet<(&str, &str)> = g
        .links
        .iter()
        .filter_map(|l| {
            Some((
                l.source_concept_id.as_str(),
                l.target_concept_id.as_deref()?,
            ))
        })
        .collect();
    let mut problems = listing.problems.clone();
    problems.extend(g.problems_json());
    let words = regex::Regex::new(r"\w+").expect("static regex");
    let mut results = Vec::new();
    for id in ids {
        let Some(c) = listing.concepts.iter().find(|c| &c.entry.concept_id == id) else {
            let root = display(&bundle.bundle_root);
            problems.push(listing::problem(
                id,
                &root,
                "unknown-concept",
                &format!("Unknown concept ID: {id}"),
            ));
            continue;
        };
        let text = [
            c.title.as_deref().unwrap_or(""),
            c.description.as_deref().unwrap_or(""),
            &c.entry.body,
        ]
        .join("\n");
        let terms: std::collections::BTreeSet<&str> =
            words.find_iter(&text).map(|m| m.as_str()).collect();
        let mut neighbours = Vec::new();
        if !terms.is_empty() {
            let query = terms
                .iter()
                .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
                .collect::<Vec<_>>()
                .join(" OR ");
            let mut stmt = conn
                .prepare(
                    "SELECT concept_id, path, bm25(concept_fts, 0, 0, 10.0, 5.0, 0, 1.0) AS rank
                     FROM concept_fts WHERE concept_fts MATCH ?1 AND concept_id != ?2 ORDER BY rank, path",
                )
                .map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(
                    params![format!("{{title description body}} : ({query})"), id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            -r.get::<_, f64>(2)?,
                        ))
                    },
                )
                .map_err(|e| e.to_string())?;
            for row in rows {
                let row = row.map_err(|e| e.to_string())?;
                if linked.contains(&(id.as_str(), row.0.as_str()))
                    || linked.contains(&(row.0.as_str(), id.as_str()))
                {
                    continue;
                }
                neighbours.push(row);
                if neighbours.len() == 3 {
                    break;
                }
            }
        }
        results.push((id.clone(), neighbours));
    }
    Ok((results, problems))
}

/// `unlinked-mentions`: concept titles mentioned in other concepts' visible
/// prose without a body link to that concept. Read-only.
pub fn unlinked_mentions(bundle: &Bundle, refresh: bool) -> Result<(Value, String), String> {
    let mut conn = crate::cache::open(bundle, "unlinked-mentions")?;
    let mut problems = Vec::new();
    if refresh {
        let manifest = scan::scan(bundle);
        let listing = listing::list(bundle, &manifest);
        problems.extend(listing.problems.iter().cloned());
        refresh_index(&mut conn, bundle, &listing).map_err(|e| e.to_string())?;
    }
    let mut concepts: Vec<(String, String, String)> = Vec::new();
    if has_index(&conn) {
        let mut stmt = conn
            .prepare("SELECT concept_id, path, title FROM concept_fts")
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map([], |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get::<_, Option<String>>(2)?.unwrap_or_default(),
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            concepts.push(row.map_err(|e| e.to_string())?);
        }
    }
    concepts.sort();

    let okf_version = crate::graph::declared_okf_version(bundle);
    let mut linked = std::collections::HashSet::new();
    let mut prose = Vec::new();
    for (id, rel, _) in &concepts {
        let path = bundle.bundle_root.join(rel);
        let parsed = std::fs::read_to_string(&path)
            .map_err(|e| ("read-error", e.to_string()))
            .and_then(|c| doc::parse(&c).map_err(|e| ("parse-error", e)));
        let document = match parsed {
            Ok(d) => d,
            Err((kind, message)) => {
                problems.push(listing::problem(id, &display(&path), kind, &message));
                continue;
            }
        };
        let entry = scan::Entry {
            concept_id: id.clone(),
            path: path.clone(),
            content: String::new(),
            body: document.body.clone(),
            frontmatter: Default::default(),
        };
        for l in crate::md::links(&document.body) {
            if let Some(t) = crate::graph::resolve_link(bundle, &entry, l, okf_version)
                .and_then(|l| l.target_concept_id)
            {
                linked.insert((id.clone(), t));
            }
        }
        prose.push((id.clone(), rel.clone(), crate::md::prose(&document.body)));
    }

    conn.execute_batch(
        "CREATE VIRTUAL TABLE temp.unlinked_mentions_fts USING fts5(
            concept_id UNINDEXED, path UNINDEXED, body, tokenize = 'unicode61');",
    )
    .map_err(|e| e.to_string())?;
    for (id, rel, text) in &prose {
        conn.execute(
            "INSERT INTO unlinked_mentions_fts (concept_id, path, body) VALUES (?,?,?)",
            params![id, rel, text],
        )
        .map_err(|e| e.to_string())?;
    }
    let mut suggestions = Vec::new();
    let mut stmt = conn
        .prepare(
            "SELECT concept_id, path, snippet(unlinked_mentions_fts, -1, '[', ']', '...', 16)
             FROM unlinked_mentions_fts WHERE unlinked_mentions_fts MATCH ?1 AND concept_id != ?2
             ORDER BY concept_id",
        )
        .map_err(|e| e.to_string())?;
    for (target_id, target_rel, title) in concepts.iter().filter(|c| !c.2.is_empty()) {
        let Some(q) = fts_query(title) else { continue };
        let rows = stmt
            .query_map(params![format!("body : ({q})"), target_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in rows {
            let (source_id, source_rel, snippet) = row.map_err(|e| e.to_string())?;
            if !linked.insert((source_id.clone(), target_id.clone())) {
                continue;
            }
            let source_path = bundle.bundle_root.join(&source_rel);
            let target_path = bundle.bundle_root.join(target_rel);
            let href = crate::md::relative_href(
                &target_path,
                source_path.parent().unwrap_or(&bundle.bundle_root),
            );
            suggestions.push(json!({
                "source_concept_id": source_id,
                "source_path": display(&source_path),
                "target_concept_id": target_id,
                "target_path": display(&target_path),
                "target_title": title,
                "target_href": href,
                "matched_text": snippet.filter(|s| !s.is_empty()).unwrap_or_else(|| title.clone()),
            }));
        }
    }
    suggestions.sort_by(|a, b| {
        (
            a["source_concept_id"].as_str(),
            a["target_concept_id"].as_str(),
        )
            .cmp(&(
                b["source_concept_id"].as_str(),
                b["target_concept_id"].as_str(),
            ))
    });
    let summary = format!(
        "Found {} unlinked mention suggestion(s) in bundle '{}', {} problems",
        suggestions.len(),
        bundle.name,
        problems.len()
    );
    Ok((
        json!({"bundle": bundle.name, "suggestions": suggestions, "problems": problems}),
        summary,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_quoted_and_query() {
        assert_eq!(
            fts_query("widgets, \"gizmo\"").as_deref(),
            Some("\"widgets\" AND \"gizmo\"")
        );
        assert_eq!(fts_query("--"), None);
    }
}
