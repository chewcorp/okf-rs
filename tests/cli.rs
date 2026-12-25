//! The contract scripts and CI rely on for the read and gate commands: JSON on
//! stdout, one summary line on stderr, exit 0 (ok), 1 (validation errors) or 2
//! (bad config), and no change to the bundle. Every expected value is worked
//! out from the files in `tests/fixtures`.

mod common;

use std::path::Path;

use common::{bundle, run, snapshot};
use serde_json::{Value, json};

/// Run a read command, check it left the bundle alone, and parse its JSON.
fn read(root: &Path, args: &[&str], code: i32, stderr: &str) -> Value {
    let before = snapshot(root);
    let stdout = run(root, args, code, stderr);
    assert_eq!(before, snapshot(root), "{args:?} changed the bundle");
    serde_json::from_str(&stdout).unwrap()
}

fn at(root: &Path, rel: &str) -> String {
    root.join(rel).display().to_string()
}

const DEMO: [&str; 2] = ["--bundle", "demo"];

fn demo<'a>(args: &[&'a str]) -> Vec<&'a str> {
    [args, &DEMO].concat()
}

#[test]
fn list_bundles_shows_the_resolved_config() {
    let root = bundle("read", "list-bundles");
    let got = read(&root, &["list-bundles"], 0, "Found 1 bundle(s)\n");
    let want = json!({
        "config_path": at(&root, "okf-core.toml"),
        "bundles": [{
            "name": "demo", "bundle_root": root, "profile": null,
            "okf_version": "0.3", "source": null,
        }],
    });
    assert_eq!(got, want);
}

#[test]
fn unknown_config_key_exits_2_and_names_the_key() {
    let root = bundle("bad-config", "bad-config");
    let stderr = format!(
        "Configuration error: Invalid OKF configuration in {}: \
         bundles.demo.not_a_real_key: Extra inputs are not permitted\n",
        at(&root, "okf-core.toml")
    );
    assert_eq!(run(&root, &["list-bundles"], 2, &stderr), "");
}

/// A broken link is not a validation error; OKF allows links to notes that
/// aren't written yet.
#[test]
fn validate_passes_a_bundle_whose_only_flaw_is_a_broken_link() {
    let root = bundle("read", "validate");
    let stderr = "Validated bundle 'demo': 0 errors, 0 warnings\n";
    let got = read(&root, &demo(&["validate"]), 0, stderr);
    assert_eq!(got, json!({"bundle": "demo", "findings": {}}));
}

/// `type` is the one frontmatter field OKF requires.
#[test]
fn validate_exits_1_when_type_is_missing() {
    let root = bundle("missing-type", "missing-type");
    let stderr = "Validated bundle 'demo': 1 errors, 0 warnings\n";
    let got = read(&root, &demo(&["validate"]), 1, stderr);
    let want = json!({"bundle": "demo", "findings": {
        at(&root, "notes/missing-type.md"): [{
            "severity": "error", "message": "Missing required frontmatter field: type",
            "field": "type", "line": null,
        }],
    }});
    assert_eq!(got, want);
}

/// `scan` lists files as they are, so a missing `type` is not its problem.
/// The size and digest are what `wc -c` and `sha256sum` print for each file.
#[test]
fn scan_reports_size_digest_and_frontmatter() {
    let root = bundle("missing-type", "scan-invalid");
    let stderr = "Scanned bundle 'demo': 1 concepts, 0 problems\n";
    let got = read(&root, &demo(&["scan"]), 0, stderr);
    let want = json!({"bundle": "demo", "problems": [], "cache_problems": [], "concepts": [{
        "concept_id": "notes/missing-type", "path": at(&root, "notes/missing-type.md"),
        "size": 68,
        "sha256": "411a174313c34c2a8b7d90f88ee860434fd3599de09c1cfdcf7803479724c4da",
        "frontmatter": {"title": "No Type"},
    }]});
    assert_eq!(got, want);

    let root = bundle("read", "scan");
    let stderr = "Scanned bundle 'demo': 3 concepts, 0 problems\n";
    let got = read(&root, &demo(&["scan"]), 0, stderr);
    let ids: Vec<_> = got["concepts"].as_array().unwrap().iter().collect();
    assert_eq!(ids.len(), 3);
    assert_eq!(ids[0]["concept_id"], "notes/alpha");
    assert_eq!(ids[1]["concept_id"], "notes/beta");
    assert_eq!(ids[2]["concept_id"], "notes/gamma");
    assert_eq!(ids[0]["frontmatter"]["title"], "Alpha Note");
}

/// Alpha links to Beta, and nothing links to or from Gamma. With damping 0.85
/// and dangling rank spread evenly, Alpha and Gamma each have rank r and Beta
/// has 1.85r, so r = 1/3.85.
#[test]
fn list_concepts_adds_graph_counts_on_request() {
    let root = bundle("read", "list-concepts");
    let concept = |slug: &str, title: &str, desc: &str, out: Value, inn: Value| {
        json!({
            "concept_id": format!("notes/{slug}"), "path": at(&root, &format!("notes/{slug}.md")),
            "type": "concept", "title": title, "description": desc, "fields": {},
            "frontmatter": {"type": "concept", "title": title, "description": desc},
            "outbound_link_count": out, "inbound_link_count": inn,
            "pagerank": null, "content": null,
        })
    };
    let list = |counts: [(Value, Value); 3], orphans: Value| {
        let [a, b, g] = counts;
        json!({
            "bundle": "demo", "problems": [], "cache_problems": [], "orphans": orphans,
            "concepts": [
                concept("alpha", "Alpha Note", "A small alpha concept for conformance.", a.0, a.1),
                concept("beta", "Beta Note", "A beta concept that mentions widgets once.", b.0, b.1),
                concept("gamma", "Gamma Note", "An orphan concept with no links.", g.0, g.1),
            ],
        })
    };

    let stderr = "Listed bundle 'demo': 3 concepts, 0 problems\n";
    let got = read(&root, &demo(&["list-concepts"]), 0, stderr);
    let none = || (Value::Null, Value::Null);
    assert_eq!(got, list([none(), none(), none()], json!([])));

    let stderr = "Listed bundle 'demo': 3 concepts, 0 problems, 1 orphans\n";
    let args = demo(&["list-concepts", "--with-graph-counts"]);
    let mut got = read(&root, &args, 0, stderr);
    let ranks: Vec<f64> = got["concepts"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .map(|c| c["pagerank"].take().as_f64().unwrap())
        .collect();
    for (rank, share) in ranks.iter().zip([1.0, 1.85, 1.0]) {
        assert!((rank - share / 3.85).abs() < 1e-6, "{ranks:?}");
    }
    let counts = [
        (json!(1), json!(0)),
        (json!(0), json!(1)),
        (json!(0), json!(0)),
    ];
    assert_eq!(got, list(counts, json!(["notes/gamma"])));
}

/// Beta has the word in its description and its body, Alpha only in its body,
/// so Beta ranks first. Scores are bm25: lower is better. Gamma has no match.
#[test]
fn search_ranks_the_note_with_more_matches_first() {
    let root = bundle("read", "search");
    let stderr = "Searched bundle 'demo': 2 results, 0 problems\n";
    let args = demo(&["search", "widgets", "--limit", "10"]);
    let mut got = read(&root, &args, 0, stderr);
    let scores: Vec<f64> = got["results"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .map(|r| r["score"].take().as_f64().unwrap())
        .collect();
    assert!(scores[0] < scores[1] && scores[1] < 0.0, "{scores:?}");
    let want = json!({"bundle": "demo", "query": "widgets", "problems": [], "results": [
        {
            "concept_id": "notes/beta", "path": at(&root, "notes/beta.md"),
            "title": "Beta Note", "description": "A beta concept that mentions widgets once.",
            "score": null, "snippets": ["A beta concept that mentions [widgets] once."],
        },
        {
            "concept_id": "notes/alpha", "path": at(&root, "notes/alpha.md"),
            "title": "Alpha Note", "description": "A small alpha concept for conformance.",
            "score": null,
            "snippets": ["\nAlpha discusses [widgets] and links to [Beta Note](beta.md).\n"],
        },
    ]});
    assert_eq!(got, want);

    let stderr = "Searched bundle 'demo': 1 results, 0 problems\n";
    let args = demo(&["search", "widgets", "--limit", "1"]);
    let got = read(&root, &args, 0, stderr);
    assert_eq!(got["results"][0]["concept_id"], "notes/beta");
}

/// One step from Alpha reaches Beta over its outbound link. The pack carries
/// each note's exact text and its length in characters.
#[test]
fn context_packs_the_seed_and_its_neighbour() {
    let root = bundle("read", "context");
    let files = snapshot(&root);
    let entry = |slug: &str, title: &str, reason: &str, distance: u32| {
        let content = &files[Path::new(&format!("notes/{slug}.md"))];
        json!({
            "concept_id": format!("notes/{slug}"), "path": at(&root, &format!("notes/{slug}.md")),
            "title": title, "selection_reason": reason, "graph_distance": distance,
            "char_count": content.chars().count(), "content": content,
        })
    };
    let stderr = "Built context pack for bundle 'demo': 2 entries, 0 omitted, 0 problems\n";
    let args = demo(&["context", "--seed", "notes/alpha", "--depth", "1"]);
    let got = read(&root, &args, 0, stderr);
    let want = json!({
        "bundle": "demo", "seeds": ["notes/alpha"], "omitted_concept_ids": [],
        "problems": [], "cache_problems": [],
        "entries": [
            entry("alpha", "Alpha Note", "seed", 0),
            entry("beta", "Beta Note", "outbound-link", 1),
        ],
    });
    assert_eq!(got, want);
}

/// `graph --broken` exits 0 with broken links present; consumers read the JSON.
#[test]
fn graph_separates_resolved_and_broken_links() {
    let root = bundle("read", "graph");
    let link = |from: &str, text: &str, to: &str| {
        json!({
            "source_concept_id": format!("notes/{from}"),
            "source_path": at(&root, &format!("notes/{from}.md")),
            "text": text, "target": format!("{to}.md"), "title": null,
            "target_path": at(&root, &format!("notes/{to}.md")),
            "target_concept_id": format!("notes/{to}"),
        })
    };
    let broken = json!([link("beta", "missing page", "missing")]);
    let stderr = "Built graph for bundle 'demo': 3 concepts, 1 links, 1 broken\n";

    let want = json!({
        "bundle": "demo", "concepts": ["notes/alpha", "notes/beta", "notes/gamma"],
        "links": [link("alpha", "Beta Note", "beta")], "broken_links": broken,
        "problems": [], "cache_problems": [],
    });
    assert_eq!(read(&root, &demo(&["graph"]), 0, stderr), want);

    let want = json!({
        "bundle": "demo", "broken_links": broken, "problems": [], "cache_problems": [],
    });
    let got = read(&root, &demo(&["graph", "--broken"]), 0, stderr);
    assert_eq!(got, want);
}

/// The version names this product only.
#[test]
fn version_is_the_crate_version() {
    let root = bundle("read", "version");
    let want = concat!("okf ", env!("CARGO_PKG_VERSION"), " (okf-rs)\n");
    assert_eq!(run(&root, &["--version"], 0, ""), want);
}
