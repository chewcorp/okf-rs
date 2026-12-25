//! The bundle's `okf-cache.db`, schema version 2. Newer okf-core versions use a
//! later schema, so okf-rs and okf-core each need their own `okf_cache_dir`.

use std::path::PathBuf;

use rusqlite::Connection;
use serde_json::{Value, json};

use crate::config::Bundle;
use crate::paths::display;

pub const CURRENT_SCHEMA_VERSION: i64 = 2;

const MIGRATE_0_TO_1: &str = "
CREATE TABLE IF NOT EXISTS concepts (
    concept_id TEXT PRIMARY KEY,
    stable_id TEXT,
    path TEXT NOT NULL,
    sha256 TEXT NOT NULL,
    mtime_ns INTEGER NOT NULL,
    size INTEGER NOT NULL,
    frontmatter TEXT NOT NULL,
    links_resolved INTEGER DEFAULT 0,
    pagerank REAL DEFAULT 0.0,
    ctime_ns INTEGER DEFAULT 0 NOT NULL
);
CREATE TABLE IF NOT EXISTS links (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    source_concept_id TEXT NOT NULL,
    target_concept_id TEXT,
    text TEXT NOT NULL,
    target TEXT NOT NULL,
    FOREIGN KEY (source_concept_id) REFERENCES concepts(concept_id) ON DELETE CASCADE
);
CREATE INDEX IF NOT EXISTS idx_links_source ON links(source_concept_id);
CREATE INDEX IF NOT EXISTS idx_concepts_path ON concepts(path);
";

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum State {
    Absent,
    Uninitialized,
    Current,
    Outdated(i64),
    Newer(i64),
}

pub fn db_path(bundle: &Bundle) -> Option<PathBuf> {
    bundle
        .okf_cache_dir
        .as_ref()
        .map(|d| d.join("okf-cache.db"))
}

fn connect(path: &PathBuf) -> rusqlite::Result<Connection> {
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_secs(30))?;
    Ok(conn)
}

fn classify(conn: &Connection) -> rusqlite::Result<State> {
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(match version {
        v if v > CURRENT_SCHEMA_VERSION => State::Newer(v),
        CURRENT_SCHEMA_VERSION => State::Current,
        0 => {
            let tables: i64 = conn.query_row(
                "SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('concepts','concept_fts')",
                [],
                |r| r.get(0),
            )?;
            if tables > 0 {
                State::Outdated(0)
            } else {
                State::Uninitialized
            }
        }
        v => State::Outdated(v),
    })
}

pub fn inspect(bundle: &Bundle) -> Result<State, String> {
    let Some(path) = db_path(bundle) else {
        return Ok(State::Absent);
    };
    if !path.exists() {
        return Ok(State::Absent);
    }
    connect(&path)
        .and_then(|c| classify(&c))
        .map_err(|e| e.to_string())
}

fn refusal(state: State) -> Option<(&'static str, String)> {
    match state {
        State::Outdated(found) => Some((
            "cache-needs-migration",
            format!(
                "cache schema version {found} requires migration to {CURRENT_SCHEMA_VERSION}; run okf migrate-db"
            ),
        )),
        State::Newer(found) => Some((
            "cache-unsupported-version",
            format!(
                "cache schema version {found} is newer than the supported version {CURRENT_SCHEMA_VERSION}; upgrade okf"
            ),
        )),
        _ => None,
    }
}

/// `cache_problems`: why a configured cache was skipped. Never affects exit codes.
pub fn problems(bundle: &Bundle) -> Vec<Value> {
    let (Some(path), Ok(state)) = (db_path(bundle), inspect(bundle)) else {
        return vec![];
    };
    refusal(state)
        .map(|(kind, message)| {
            vec![json!({"db_path": display(&path), "kind": kind, "message": message})]
        })
        .unwrap_or_default()
}

pub fn skipped_line(bundle: &Bundle, problems: &[Value]) -> Option<String> {
    if problems.is_empty() {
        return None;
    }
    let reasons: Vec<&str> = problems
        .iter()
        .filter_map(|p| p["message"].as_str())
        .collect();
    Some(format!(
        "Cache skipped for bundle '{}': {}",
        bundle.name,
        reasons.join("; ")
    ))
}

/// Run every migration from `from` to the current version in one transaction.
pub fn upgrade(conn: &mut Connection, from: i64) -> rusqlite::Result<Vec<i64>> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut applied = Vec::new();
    for target in (from + 1)..=CURRENT_SCHEMA_VERSION {
        match target {
            1 => {
                let has_ctime: bool = tx
                    .prepare("SELECT 1 FROM pragma_table_info('concepts') WHERE name='ctime_ns'")?
                    .exists([])?;
                let has_concepts: bool = tx
                    .prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='concepts'")?
                    .exists([])?;
                if has_concepts && !has_ctime {
                    tx.execute_batch(
                        "ALTER TABLE concepts ADD COLUMN ctime_ns INTEGER DEFAULT 0 NOT NULL;",
                    )?;
                }
                tx.execute_batch(MIGRATE_0_TO_1)?;
            }
            2 => {
                let has_title: bool = tx
                    .prepare("SELECT 1 FROM pragma_table_info('links') WHERE name='title'")?
                    .exists([])?;
                if !has_title {
                    tx.execute_batch(
                        "ALTER TABLE links ADD COLUMN title TEXT;
                         UPDATE concepts SET links_resolved = 0 WHERE links_resolved = 1;",
                    )?;
                }
            }
            _ => unreachable!("no migration to {target}"),
        }
        tx.pragma_update(None, "user_version", target)?;
        applied.push(target);
    }
    tx.commit()?;
    Ok(applied)
}

/// Open the cache at the current schema, creating it when absent. An outdated
/// or newer file is refused: only `migrate-db` changes an existing schema.
pub fn open(bundle: &Bundle, feature: &str) -> Result<Connection, String> {
    let Some(path) = db_path(bundle) else {
        return Err(format!(
            "okf_cache_dir is not configured; enable bundle-level caching to use {feature}"
        ));
    };
    let fail = |e: &dyn std::fmt::Display| format!("cache database could not be opened: {e}");
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| fail(&e))?;
    }
    let mut conn = connect(&path).map_err(|e| fail(&e))?;
    let state = classify(&conn).map_err(|e| fail(&e))?;
    if let Some((_, message)) = refusal(state) {
        return Err(message);
    }
    if state != State::Current {
        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| fail(&e))?;
        upgrade(&mut conn, 0).map_err(|e| fail(&e))?;
    }
    Ok(conn)
}

/// `migrate-db`: the JSON report and stderr summary, or (message, exit code).
pub fn migrate(bundle: &Bundle, dry_run: bool) -> Result<(Value, String), (String, u8)> {
    let Some(path) = db_path(bundle) else {
        return Err((
            format!(
                "Bundle '{}' has no okf_cache_dir configured; there is no cache database to migrate",
                bundle.name
            ),
            2,
        ));
    };
    let state = inspect(bundle).map_err(|e| {
        (
            format!("Cache migration error: cache database could not be read: {e}"),
            1,
        )
    })?;
    let (name, found) = match state {
        State::Absent => ("absent", None),
        State::Uninitialized => ("uninitialized", Some(0)),
        State::Current => ("current", Some(CURRENT_SCHEMA_VERSION)),
        State::Outdated(v) => ("outdated", Some(v)),
        State::Newer(_) => {
            let msg = refusal(state).map(|(_, m)| m).unwrap_or_default();
            return Err((format!("Cache migration error: {msg}"), 1));
        }
    };
    let changing = state != State::Current;
    let initialize = matches!(state, State::Absent | State::Uninitialized);
    let mut out = json!({
        "bundle": bundle.name,
        "db_path": display(&path),
        "found_state": name,
        "found_version": found,
        "current_version": CURRENT_SCHEMA_VERSION,
        "dry_run": dry_run,
    });
    if dry_run {
        out["would_change"] = json!(changing);
    } else {
        let mut applied = Vec::new();
        if changing {
            let fail = |e: &dyn std::fmt::Display| {
                (
                    format!("Cache migration error: cache migration failed: {e}"),
                    1,
                )
            };
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|e| fail(&e))?;
            }
            let mut conn = connect(&path).map_err(|e| fail(&e))?;
            conn.pragma_update(None, "journal_mode", "WAL")
                .map_err(|e| fail(&e))?;
            applied = upgrade(&mut conn, found.unwrap_or(0)).map_err(|e| fail(&e))?;
        }
        out["changed"] = json!(changing);
        out["applied_versions"] = json!(applied);
    }
    let summary = if !changing {
        format!(
            "Cache for bundle '{}' is already at schema version {CURRENT_SCHEMA_VERSION}",
            bundle.name
        )
    } else if initialize {
        let verb = if dry_run {
            "Dry run: would initialize"
        } else {
            "Initialized"
        };
        format!(
            "{verb} cache for bundle '{}' at schema version {CURRENT_SCHEMA_VERSION}",
            bundle.name
        )
    } else {
        let verb = if dry_run {
            "Dry run: would migrate"
        } else {
            "Migrated"
        };
        format!(
            "{verb} cache for bundle '{}' from schema version {} to {CURRENT_SCHEMA_VERSION}",
            bundle.name,
            found.unwrap_or(0)
        )
    };
    Ok((out, summary))
}
