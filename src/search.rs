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
