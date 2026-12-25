//! `okf`: Open Knowledge Format bundle tools.

mod cache;
mod config;
mod context;
mod doc;
mod graph;
mod graph_report;
mod index;
mod listing;
mod md;
mod paths;
mod pull;
mod scan;
mod search;
mod serve;
mod validate;
mod write;

use std::process::ExitCode;

use clap::{Args, Parser, Subcommand, ValueEnum};
use serde_json::{Value, json};

use config::{Bundle, Config};
use paths::display;

#[derive(Parser)]
#[command(name = "okf", about = "Open Knowledge Format bundle tools.", version = concat!(env!("CARGO_PKG_VERSION"), " (okf-rs)"))]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Args)]
struct Common {
    /// Path to okf-core.toml (default: search upward from cwd).
    #[arg(long = "config", value_name = "PATH")]
    config: Option<String>,
    /// Named bundle from config.
    #[arg(long = "bundle", value_name = "NAME", default_value = "default")]
    bundle: String,
}

#[derive(Clone, Copy, ValueEnum)]
enum Dir {
    Outbound,
    Inbound,
    Both,
}

#[derive(Subcommand)]
enum Command {
    /// List configured bundles.
    ListBundles {
        #[arg(long = "config", value_name = "PATH")]
        config: Option<String>,
    },
    /// Copy a bundle from its configured git source (needs git).
    Pull {
        #[command(flatten)]
        common: Common,
    },
    /// Validate a bundle's concepts, indexes and logs.
    Validate {
        #[command(flatten)]
        common: Common,
        #[arg(short, long)]
        quiet: bool,
    },
    /// List concepts with metadata.
    ListConcepts {
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        with_graph_counts: bool,
        #[arg(long)]
        with_content: bool,
    },
    /// Full-text search over concepts (needs okf_cache_dir).
    Search {
        query: String,
        #[command(flatten)]
        common: Common,
        #[arg(long, default_value_t = 10, value_name = "N")]
        limit: u64,
        #[arg(long)]
        no_refresh: bool,
    },
    /// Build a deterministic context pack from seed concepts.
    Context {
        #[command(flatten)]
        common: Common,
        #[arg(long = "seed", required = true, value_name = "CONCEPT_ID")]
        seeds: Vec<String>,
        #[arg(long, default_value_t = 1, value_name = "N")]
        depth: u64,
        #[arg(long, value_enum, default_value = "both")]
        direction: Dir,
        #[arg(long, value_name = "N")]
        budget_chars: Option<u64>,
    },
    /// Scan a bundle and emit a JSON manifest.
    Scan {
        #[command(flatten)]
        common: Common,
        #[arg(short, long)]
        quiet: bool,
    },
    /// Generate index.md for a bundle directory.
    Index {
        #[command(flatten)]
        common: Common,
        /// Directory to generate index for (default: bundle root).
        #[arg(long, value_name = "PATH")]
        directory: Option<String>,
        /// Drop the root okf_version declaration when config omits okf_version.
        #[arg(long)]
        force: bool,
        #[arg(short, long)]
        quiet: bool,
        /// Also index nested concept-bearing directories.
        #[arg(long)]
        recurse: bool,
    },
    /// Bring a bundle's SQLite cache database to the current schema version.
    MigrateDb {
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Show up to three unlinked lexical neighbours per concept.
    Similar {
        #[arg(required = true, value_name = "CONCEPT_ID")]
        concept_ids: Vec<String>,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        json: bool,
    },
    /// Find visible concept-title mentions without Markdown links.
    UnlinkedMentions {
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        no_refresh: bool,
        /// Write selected suggestions into their source concept's body as inline Markdown links
        #[arg(long)]
        apply: bool,
        /// With --apply, restrict which suggestions to write (repeatable)
        #[arg(long = "select", value_name = "SOURCE_ID:TARGET_ID")]
        select: Vec<String>,
        /// With --apply, the section heading applied suggestions are appended under
        #[arg(long, default_value = "See also", value_name = "TEXT")]
        heading: String,
        /// With --apply, the heading level (1-6) for --heading
        #[arg(long, default_value_t = 2, value_name = "N", value_parser = clap::value_parser!(u8).range(1..=6))]
        heading_level: u8,
    },
    /// Relocate a concept file, rewriting inbound Markdown links across the bundle.
    Move {
        source: String,
        dest: String,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Append one entry to the bundle-root log.md.
    LogAppend {
        content: String,
        #[arg(long, value_name = "YYYY-MM-DD")]
        date: Option<String>,
        #[arg(long, value_name = "LABEL")]
        kind: Option<String>,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Add one `sources` provenance entry to PATH's frontmatter.
    SourceAdd {
        path: String,
        #[arg(long)]
        resource: String,
        #[arg(long)]
        id: Option<String>,
        #[arg(long)]
        title: Option<String>,
        #[arg(long, value_name = "ACTOR")]
        author: Option<String>,
        #[arg(long, value_name = "N")]
        usage_count: Option<u64>,
        #[arg(long, value_name = "YYYY-MM-DD")]
        last_modified: Option<String>,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Stamp PATH's frontmatter with a `generated` trust record.
    StampGenerated {
        path: String,
        #[arg(long, value_name = "ACTOR")]
        by: String,
        #[arg(long, value_name = "ISO8601")]
        at: Option<String>,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Append a `verified` trust event to PATH's frontmatter.
    StampVerified {
        path: String,
        #[arg(long, value_name = "ACTOR")]
        by: String,
        #[arg(long, value_name = "ISO8601")]
        at: Option<String>,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Set PATH's top-level `status` lifecycle field.
    StampStatus {
        path: String,
        #[arg(long, value_parser = ["draft", "stable", "deprecated"])]
        status: String,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Set PATH's top-level `stale_after` lifecycle field.
    StampStaleAfter {
        path: String,
        #[arg(long, value_name = "YYYY-MM-DD")]
        stale_after: String,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Report broken concept links (okf-rs has no repair plugins).
    GraphRepair {
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        dry_run: bool,
    },
    /// Retrieve, generate, or write a stable ID for a concept.
    StableId {
        concept_id: Option<String>,
        #[command(flatten)]
        common: Common,
        #[arg(long)]
        force: bool,
        #[arg(long)]
        write: bool,
    },
    /// Inspect Markdown links and graph traversal for a bundle.
    Graph {
        #[command(flatten)]
        common: Common,
        #[arg(long = "concept", value_name = "CONCEPT_ID")]
        concept: Option<String>,
        #[arg(long, default_value_t = 1, value_name = "N")]
        depth: u64,
        #[arg(long)]
        broken: bool,
    },
    /// Write generated graph diagnostics and a selected-only SUMMARY.md rollup
    GraphReport {
        #[arg(long, value_name = "PATH")]
        config: Option<String>,
        /// Named bundle (repeatable; default: all configured bundles)
        #[arg(long = "bundle", value_name = "NAME")]
        bundles: Vec<String>,
        /// Output directory (default: <project-root>/wiki-graph-out)
        #[arg(long, value_name = "DIR")]
        output: Option<std::path::PathBuf>,
        /// Print a compact run-result JSON object on stdout
        #[arg(long)]
        json: bool,
    },
    /// Show essential onboarding guidance and discovery pointers
    Orient,
    /// Serve one bundle read-only on localhost
    Serve {
        #[command(flatten)]
        common: Common,
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        #[arg(long, default_value_t = 8080)]
        port: u16,
    },
}

/// A failed command: message for stderr and the exit code.
struct Fail(String, u8);

fn load_config(path: Option<&str>) -> Result<Config, Fail> {
    config::load(path).map_err(|e| Fail(format!("Configuration error: {e}"), 2))
}

fn load(common: &Common) -> Result<(Config, Bundle), Fail> {
    let cfg = load_config(common.config.as_deref())?;
    let Some(bundle) = cfg.bundle(&common.bundle).cloned() else {
        let mut names: Vec<&str> = cfg.bundles.iter().map(|b| b.name.as_str()).collect();
        names.sort();
        let available = if names.is_empty() {
            "(none)".to_string()
        } else {
            names.join(", ")
        };
        return Err(Fail(
            format!(
                "Bundle {} not found. Available: {available}",
                doc::repr_str(&common.bundle)
            ),
            2,
        ));
    };
    Ok((cfg, bundle))
}

/// JSON and stderr line for a one-document stamp. `msgs` = (would, done, noop).
fn report_edit(bundle: &Bundle, e: &write::Edit, dry_run: bool, msgs: (&str, &str, &str)) {
    let p = display(&e.path);
    let key = if dry_run { "would_change" } else { "changed" };
    print_json(&json!({"bundle": bundle.name, "path": p, key: e.changed}));
    let line = match (dry_run, e.changed) {
        (true, true) => format!("Dry run: {} {p}", msgs.0),
        (false, true) => format!("{} {p}", msgs.1),
        (true, false) => format!("Dry run: {}", msgs.2.replace("{p}", &p)),
        (false, false) => {
            let m = msgs.2.replace("{p}", &p);
            let mut c = m.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or(m)
        }
    };
    eprintln!("{line}");
}

fn print_json(v: &Value) {
    println!(
        "{}",
        serde_json::to_string_pretty(v).expect("JSON values always serialise")
    );
}

fn print_cache_line(bundle: &Bundle, problems: &[Value]) {
    if let Some(line) = cache::skipped_line(bundle, problems) {
        eprintln!("{line}");
    }
}

fn run(cli: Cli) -> Result<u8, Fail> {
    match cli.command {
        Command::ListBundles { config } => {
            let cfg = load_config(config.as_deref())?;
            let mut bundles: Vec<&Bundle> = cfg.bundles.iter().collect();
            bundles.sort_by(|a, b| a.name.cmp(&b.name));
            let items: Vec<Value> = bundles
                .iter()
                .map(|b| {
                    json!({
                        "name": b.name,
                        "bundle_root": display(&b.bundle_root),
                        "profile": b.profile,
                        "okf_version": b.okf_version,
                        "source": b.source.as_ref().map(|s| json!({"url": s.url, "ref": s.r#ref, "subpath": s.subpath})),
                    })
                })
                .collect();
            print_json(
                &json!({"config_path": cfg.config_path.as_deref().map(display), "bundles": items}),
            );
            eprintln!("Found {} bundle(s)", items.len());
            Ok(0)
        }
        Command::Pull { common } => {
            let (cfg, bundle) = load(&common)?;
            let (commit, changed) =
                pull::pull(&bundle, &cfg.project_root).map_err(|(m, c)| Fail(m, c))?;
            print_json(&json!({"bundle": bundle.name, "commit": commit, "changed": changed}));
            let state = if changed { "Pulled" } else { "Nothing new for" };
            eprintln!("{state} bundle '{}' at commit {commit}", bundle.name);
            Ok(0)
        }
        Command::Validate { common, quiet } => {
            let (cfg, bundle) = load(&common)?;
            let findings = validate::validate(&bundle, &cfg);
            let (summary, failed) = validate::summary(&bundle.name, &findings);
            if !quiet {
                print_json(
                    &json!({"bundle": bundle.name, "findings": validate::to_json(&findings)}),
                );
            }
            eprintln!("{summary}");
            Ok(u8::from(failed))
        }
        Command::ListConcepts {
            common,
            with_graph_counts,
            with_content,
        } => {
            let (_, bundle) = load(&common)?;
            let (out, summary) = if with_graph_counts {
                let g = graph::build(&bundle);
                listing::command(&bundle, Some(&g), &g.manifest, with_content)
            } else {
                let m = scan::scan(&bundle);
                listing::command(&bundle, None, &m, with_content)
            };
            print_json(&out);
            eprintln!("{summary}");
            print_cache_line(
                &bundle,
                out["cache_problems"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
            );
            Ok(0)
        }
        Command::Search {
            query,
            common,
            limit,
            no_refresh,
        } => {
            let (_, bundle) = load(&common)?;
            let (out, summary) = search::command(&bundle, &query, limit, !no_refresh)
                .map_err(|e| Fail(format!("Search configuration error: {e}"), 2))?;
            print_json(&out);
            eprintln!("{summary}");
            Ok(0)
        }
        Command::Context {
            common,
            seeds,
            depth,
            direction,
            budget_chars,
        } => {
            let (_, bundle) = load(&common)?;
            let g = graph::build(&bundle);
            let direction = match direction {
                Dir::Outbound => context::Direction::Outbound,
                Dir::Inbound => context::Direction::Inbound,
                Dir::Both => context::Direction::Both,
            };
            let (out, summary, has_problems) =
                context::command(&bundle, &g, &seeds, depth, direction, budget_chars);
            print_json(&out);
            eprintln!("{summary}");
            print_cache_line(
                &bundle,
                out["cache_problems"]
                    .as_array()
                    .map(Vec::as_slice)
                    .unwrap_or(&[]),
            );
            Ok(u8::from(has_problems))
        }
        Command::Scan { common, quiet } => {
            let (_, bundle) = load(&common)?;
            let m = scan::scan(&bundle);
            if !quiet {
                let concepts: Vec<Value> = m
                    .concepts
                    .iter()
                    .map(|e| {
                        use sha2::Digest;
                        let bytes = std::fs::read(&e.path).unwrap_or_else(|_| e.content.as_bytes().to_vec());
                        json!({
                            "concept_id": e.concept_id,
                            "path": display(&e.path),
                            "size": bytes.len(),
                            "sha256": sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect::<String>(),
                            "frontmatter": e.frontmatter,
                        })
                    })
                    .collect();
                let problems: Vec<Value> = m
                    .problems
                    .iter()
                    .map(
                        |p| json!({"path": display(&p.path), "kind": p.kind, "message": p.message}),
                    )
                    .collect();
                let cache_problems = cache::problems(&bundle);
                print_json(
                    &json!({"bundle": bundle.name, "concepts": concepts, "problems": problems, "cache_problems": cache_problems}),
                );
                eprintln!(
                    "Scanned bundle '{}': {} concepts, {} problems",
                    bundle.name,
                    concepts.len(),
                    problems.len()
                );
                print_cache_line(&bundle, &cache_problems);
                return Ok(0);
            }
            Ok(u8::from(!m.problems.is_empty()))
        }
        Command::Index {
            common,
            directory,
            force,
            quiet,
            recurse,
        } => {
            let (cfg, bundle) = load(&common)?;
            let root = &bundle.bundle_root;
            let target = directory
                .map(|d| paths::resolve(std::path::Path::new(&d)))
                .unwrap_or_else(|| root.clone());
            if !target.starts_with(root) {
                return Err(Fail(
                    format!(
                        "--directory {} is not under bundle root {}",
                        display(&target),
                        display(root)
                    ),
                    2,
                ));
            }
            if let Some(problem) = index::write_safety_problem(&bundle) {
                if !quiet {
                    let r = json!({"path": display(&target.join("index.md")), "entries": 0,
                        "problems": [{"concept_id": "", "message": problem}], "scan_problems": [],
                        "excluded_reserved_files": [], "write_conflict": null});
                    print_json(&if recurse { json!([r]) } else { r });
                    eprintln!("{problem}");
                }
                return Ok(1);
            }
            let m = scan::scan(&bundle);
            let dirs: Vec<std::path::PathBuf> = if recurse {
                index::concept_directories(&m, root)
                    .into_iter()
                    .filter(|d| d.starts_with(&target))
                    .collect()
            } else {
                vec![target]
            };
            let mut results = Vec::new();
            let mut failed = false;
            for d in &dirs {
                let rel = paths::rel_posix(d, root).unwrap_or_default();
                let label = if recurse && !rel.is_empty() && rel != "." {
                    format!(" at {}", doc::repr_str(&rel))
                } else {
                    String::new()
                };
                let r = index::index_directory(&bundle, &cfg, &m, d, force, &label);
                failed |= r.failed;
                if !quiet {
                    eprintln!("{}", r.line);
                }
                results.push(r.json);
            }
            if !quiet {
                print_json(&if recurse {
                    Value::Array(results)
                } else {
                    results.remove(0)
                });
            }
            Ok(u8::from(failed))
        }
        Command::MigrateDb { common, dry_run } => {
            let (_, bundle) = load(&common)?;
            let (out, summary) = cache::migrate(&bundle, dry_run).map_err(|(m, c)| Fail(m, c))?;
            print_json(&out);
            eprintln!("{summary}");
            Ok(0)
        }
        Command::Similar {
            concept_ids,
            common,
            json,
        } => {
            let (_, bundle) = load(&common)?;
            let (results, problems) = search::similar(&bundle, &concept_ids)
                .map_err(|e| Fail(format!("Search configuration error: {e}"), 2))?;
            if json {
                let results: Vec<Value> = results
                    .iter()
                    .map(|(id, ns)| {
                        json!({"concept": id, "neighbours": ns.iter().map(|(c, p, s)| json!({"concept_id": c, "path": p, "score": s})).collect::<Vec<_>>()})
                    })
                    .collect();
                print_json(
                    &json!({"bundle": bundle.name, "results": results, "problems": problems}),
                );
            } else {
                for (id, ns) in &results {
                    println!("{id}");
                    for (_, p, s) in ns {
                        println!("  {p}  {s:?}");
                    }
                }
                for p in &problems {
                    eprintln!(
                        "{}: {}",
                        p["concept_id"].as_str().unwrap_or(""),
                        p["message"].as_str().unwrap_or("")
                    );
                }
            }
            Ok(0)
        }
        Command::UnlinkedMentions {
            common,
            no_refresh,
            apply,
            select,
            heading,
            heading_level,
        } => {
            let (_, bundle) = load(&common)?;
            let (out, summary) = search::unlinked_mentions(&bundle, !no_refresh)
                .map_err(|e| Fail(format!("Unlinked mention configuration error: {e}"), 2))?;
            if !apply {
                print_json(&out);
                eprintln!("{summary}");
                return Ok(0);
            }
            let all = out["suggestions"].as_array().cloned().unwrap_or_default();
            let pair = |s: &Value| {
                (
                    s["source_concept_id"].as_str().unwrap_or("").to_string(),
                    s["target_concept_id"].as_str().unwrap_or("").to_string(),
                )
            };
            let selected: Vec<Value> = if select.is_empty() {
                all
            } else {
                let mut wanted = Vec::new();
                for raw in &select {
                    match raw.split_once(':') {
                        Some((s, t)) if !s.is_empty() && !t.is_empty() => {
                            let p = (s.to_string(), t.to_string());
                            if !wanted.contains(&p) {
                                wanted.push(p);
                            }
                        }
                        _ => {
                            return Err(Fail(
                                format!(
                                    "Invalid --select value {}: expected SOURCE_ID:TARGET_ID",
                                    doc::repr_str(raw)
                                ),
                                2,
                            ));
                        }
                    }
                }
                let unmatched: Vec<String> = wanted
                    .iter()
                    .filter(|p| !all.iter().any(|s| pair(s) == **p))
                    .map(|(s, t)| format!("{s}:{t}"))
                    .collect();
                if !unmatched.is_empty() {
                    return Err(Fail(
                        format!(
                            "--select pair(s) not found among discovered suggestions: {}",
                            unmatched.join(", ")
                        ),
                        2,
                    ));
                }
                all.into_iter()
                    .filter(|s| wanted.contains(&pair(s)))
                    .collect()
            };
            let mut by_file: std::collections::BTreeMap<String, Vec<(String, String)>> =
                Default::default();
            for s in &selected {
                by_file
                    .entry(s["source_path"].as_str().unwrap_or("").to_string())
                    .or_default()
                    .push((
                        s["target_title"].as_str().unwrap_or("").to_string(),
                        s["target_href"].as_str().unwrap_or("").to_string(),
                    ));
            }
            let mut updated = Vec::new();
            for (path, items) in &by_file {
                let content = std::fs::read_to_string(path)
                    .map_err(|e| Fail(format!("could not read {path}: {e}"), 1))?;
                let next = write::append_section_links(&content, &heading, heading_level, items);
                if next != content {
                    std::fs::write(path, next)
                        .map_err(|e| Fail(format!("could not write {path}: {e}"), 1))?;
                    updated.push(path.clone());
                }
            }
            print_json(&json!({
                "bundle": bundle.name,
                "applied_suggestions": selected,
                "updated_files": updated,
                "problems": out["problems"],
            }));
            eprintln!(
                "{} link suggestion(s) selected in bundle {}: {} file(s) updated",
                selected.len(),
                doc::repr_str(&bundle.name),
                updated.len()
            );
            Ok(0)
        }
        Command::Move {
            source,
            dest,
            common,
            dry_run,
        } => {
            let (cfg, bundle) = load(&common)?;
            let m = write::move_concept(&bundle, &cfg, &source, &dest, dry_run)
                .map_err(|(m, c)| Fail(m, c))?;
            let (s, d) = (display(&m.source), display(&m.dest));
            let files: Vec<String> = m.updated.iter().map(|p| display(p)).collect();
            if dry_run {
                print_json(
                    &json!({"bundle": bundle.name, "source": s, "dest": d, "would_move": m.moved, "would_update_files": files}),
                );
                if m.moved {
                    eprintln!(
                        "Dry run: would move {s} to {d}; would update {} referring file(s)",
                        files.len()
                    );
                } else {
                    eprintln!(
                        "Dry run: source and destination are the same path, nothing to do: {s}"
                    );
                }
            } else {
                let regenerated: Vec<String> = m.regenerated.iter().map(|p| display(p)).collect();
                print_json(
                    &json!({"bundle": bundle.name, "source": s, "dest": d, "moved": m.moved, "updated_files": files, "regenerated_indexes": regenerated}),
                );
                if m.moved {
                    eprintln!(
                        "Moved {s} to {d}; updated {} referring file(s), regenerated {} index(es)",
                        files.len(),
                        regenerated.len()
                    );
                } else {
                    eprintln!("Source and destination are the same path; nothing to do: {s}");
                }
            }
            Ok(0)
        }
        Command::LogAppend {
            content,
            date,
            kind,
            common,
            dry_run,
        } => {
            let (_, bundle) = load(&common)?;
            let e = write::log_append(&bundle, &content, date.as_deref(), kind.as_deref(), dry_run)
                .map_err(|(m, c)| Fail(m, c))?;
            report_edit(
                &bundle,
                &e,
                dry_run,
                ("would append entry to", "Appended entry to", "{p}"),
            );
            Ok(0)
        }
        Command::SourceAdd {
            path,
            resource,
            id,
            title,
            author,
            usage_count,
            last_modified,
            common,
            dry_run,
        } => {
            let (_, bundle) = load(&common)?;
            let args = write::SourceArgs {
                resource,
                id,
                title,
                author,
                usage_count,
                last_modified,
            };
            let e =
                write::source_add(&bundle, &path, &args, dry_run).map_err(|(m, c)| Fail(m, c))?;
            report_edit(
                &bundle,
                &e,
                dry_run,
                (
                    "would add sources entry to",
                    "Added sources entry to",
                    "source already represented in {p}; nothing to do",
                ),
            );
            Ok(0)
        }
        Command::StampGenerated {
            path,
            by,
            at,
            common,
            dry_run,
        } => {
            let (_, bundle) = load(&common)?;
            let e = write::stamp_generated(&bundle, &path, &by, at.as_deref(), dry_run)
                .map_err(|(m, c)| Fail(m, c))?;
            report_edit(
                &bundle,
                &e,
                dry_run,
                (
                    "would stamp generated on",
                    "Stamped generated on",
                    "generated already up to date on {p}; nothing to do",
                ),
            );
            Ok(0)
        }
        Command::StampVerified {
            path,
            by,
            at,
            common,
            dry_run,
        } => {
            let (_, bundle) = load(&common)?;
            let e = write::stamp_verified(&bundle, &path, &by, at.as_deref(), dry_run)
                .map_err(|(m, c)| Fail(m, c))?;
            report_edit(
                &bundle,
                &e,
                dry_run,
                (
                    "would append verified event to",
                    "Appended verified event to",
                    "verified event already represented in {p}; nothing to do",
                ),
            );
            Ok(0)
        }
        Command::StampStatus {
            path,
            status,
            common,
            dry_run,
        } => {
            let (_, bundle) = load(&common)?;
            let e = write::stamp_field(&bundle, &path, "status", &status, dry_run)
                .map_err(|(m, c)| Fail(m, c))?;
            report_edit(
                &bundle,
                &e,
                dry_run,
                (
                    "would stamp status on",
                    "Stamped status on",
                    "status already up to date on {p}; nothing to do",
                ),
            );
            Ok(0)
        }
        Command::StampStaleAfter {
            path,
            stale_after,
            common,
            dry_run,
        } => {
            let (_, bundle) = load(&common)?;
            let date =
                write::validate_date(&stale_after, "stale_after").map_err(|(m, c)| Fail(m, c))?;
            let e = write::stamp_field(&bundle, &path, "stale_after", &date, dry_run)
                .map_err(|(m, c)| Fail(m, c))?;
            report_edit(
                &bundle,
                &e,
                dry_run,
                (
                    "would stamp stale_after on",
                    "Stamped stale_after on",
                    "stale_after already up to date on {p}; nothing to do",
                ),
            );
            Ok(0)
        }
        Command::GraphRepair { common, dry_run } => {
            let (_, bundle) = load(&common)?;
            let (out, summary) = write::graph_repair(&bundle, dry_run);
            print_json(&out);
            eprintln!("{summary}");
            Ok(0)
        }
        Command::StableId {
            concept_id,
            common,
            force,
            write: write_back,
        } => {
            let Some(concept_id) = concept_id else {
                if write_back || force {
                    let flag = if write_back { "--write" } else { "--force" };
                    return Err(Fail(
                        format!("Error: Cannot specify {flag} without a CONCEPT_ID"),
                        2,
                    ));
                }
                println!("{}", uuid::Uuid::new_v4());
                return Ok(0);
            };
            let (_, bundle) = load(&common)?;
            let (id, note) = write::stable_id(&bundle, &concept_id, force, write_back)
                .map_err(|(m, c)| Fail(m, c))?;
            println!("{id}");
            if let Some(n) = note {
                eprintln!("{n}");
            }
            Ok(0)
        }
        Command::Graph {
            common,
            concept,
            depth,
            broken,
        } => {
            let (_, bundle) = load(&common)?;
            let g = graph::build(&bundle);
            if let Some(id) = &concept
                && !g.contains(id)
            {
                return Err(Fail(
                    format!(
                        "Concept {} not found in bundle {}",
                        doc::repr_str(id),
                        doc::repr_str(&bundle.name)
                    ),
                    2,
                ));
            }
            let links = |pred: &dyn Fn(&graph::ConceptLink) -> bool,
                         set: &[graph::ConceptLink]|
             -> Vec<Value> {
                set.iter()
                    .filter(|l| pred(l))
                    .map(graph::ConceptLink::to_json)
                    .collect()
            };
            let cache_problems = cache::problems(&bundle);
            let mut out = if broken {
                json!({"bundle": bundle.name, "broken_links": links(&|_| true, &g.broken_links), "problems": g.problems_json()})
            } else if let Some(id) = &concept {
                json!({
                    "bundle": bundle.name,
                    "concept_id": id,
                    "outbound_links": links(&|l| &l.source_concept_id == id, &g.links),
                    "backlinks": links(&|l| l.target_concept_id.as_ref() == Some(id), &g.links),
                    "neighborhood": g.neighborhood(id, depth),
                    "broken_links": links(&|l| &l.source_concept_id == id, &g.broken_links),
                    "problems": g.problems_json(),
                })
            } else {
                let ids: Vec<&str> = g
                    .manifest
                    .concepts
                    .iter()
                    .map(|e| e.concept_id.as_str())
                    .collect();
                json!({
                    "bundle": bundle.name,
                    "concepts": ids,
                    "links": links(&|_| true, &g.links),
                    "broken_links": links(&|_| true, &g.broken_links),
                    "problems": g.problems_json(),
                })
            };
            out["cache_problems"] = Value::Array(cache_problems.clone());
            print_json(&out);
            eprintln!(
                "Built graph for bundle {}: {} concepts, {} links, {} broken",
                doc::repr_str(&bundle.name),
                g.manifest.concepts.len(),
                g.links.len(),
                g.broken_links.len()
            );
            print_cache_line(&bundle, &cache_problems);
            Ok(0)
        }
        Command::GraphReport {
            config,
            bundles,
            output,
            json,
        } => {
            let cfg = load_config(config.as_deref())?;
            let result =
                graph_report::run(&cfg, &bundles, output.as_deref()).map_err(|e| Fail(e, 2))?;
            if json {
                println!("{result}");
            } else {
                eprintln!(
                    "Wrote graph report for {} bundle(s) ({} ok, 0 failed)",
                    result["selected_bundle_names"]
                        .as_array()
                        .map_or(0, Vec::len),
                    result["rows"].as_array().map_or(0, Vec::len),
                );
            }
            Ok(0)
        }
        Command::Orient => {
            print!("{}", include_str!("orient.md"));
            Ok(0)
        }
        Command::Serve { common, host, port } => {
            let (cfg, bundle) = load(&common)?;
            let listener = serve::bind(&bundle, &host, port)
                .map_err(|e| Fail(format!("Serve error: {e}"), 1))?;
            let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
            let host = serve::url_host(&host);
            println!(
                "Serving bundle {} at http://{host}:{port}/ (browse http://{host}:{port}/.okf/ ; Ctrl-C to stop)",
                doc::repr_str(&bundle.name)
            );
            serve::serve(listener, serve::Rules::new(&bundle, &cfg));
            Ok(0)
        }
    }
}

fn main() -> ExitCode {
    match run(Cli::parse()) {
        Ok(code) => ExitCode::from(code),
        Err(Fail(message, code)) => {
            eprintln!("{message}");
            ExitCode::from(code)
        }
    }
}
