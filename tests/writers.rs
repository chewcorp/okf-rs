//! The writers change what they were asked to change and nothing else, and a
//! second run changes nothing. Expected files are the fixture text with the one
//! edit the command names.

mod common;

use std::path::{Path, PathBuf};
use std::process::Output;

use common::{bundle, run, snapshot};
use serde_json::{Value, json};

fn okf(root: &Path, args: &[&str]) -> Output {
    common::okf(root, &[args, &["--bundle", "demo"]].concat())
}

/// Run a writer on the `writers` bundle, then check stderr, that the tree is
/// exactly what `expect` makes of the old one, and that it still validates.
/// Returns the bundle root and stdout. `{}` in `stderr` stands for the root.
fn write(
    tag: &str,
    args: &[&str],
    stderr: &str,
    expect: impl FnOnce(&mut std::collections::BTreeMap<PathBuf, String>),
) -> (PathBuf, String) {
    let root = bundle("writers", tag);
    let mut want = snapshot(&root);
    expect(&mut want);
    let args = [args, &["--bundle", "demo"]].concat();
    let stderr = stderr.replace("{}", root.to_str().unwrap());
    let stdout = run(&root, &args, 0, &stderr);
    assert_eq!(snapshot(&root), want, "{args:?}");
    let check = okf(&root, &["validate"]);
    assert!(check.status.success(), "{args:?}: invalid after write");
    (root, stdout)
}

/// A writer that edits one file: `old` becomes `new`, and stdout says so.
fn edit(tag: &str, args: &[&str], file: &str, stderr: &str, old: &str, new: &str) {
    let (root, stdout) = write(tag, args, stderr, |tree| {
        let text = tree.get_mut(Path::new(file)).unwrap();
        assert_eq!(text.matches(old).count(), 1);
        *text = text.replace(old, new);
    });
    let got: Value = serde_json::from_str(&stdout).unwrap();
    let want = json!({"bundle": "demo", "path": root.join(file), "changed": true});
    assert_eq!(got, want);
}

const ALPHA_ID: &str = "x-stable-id: 3f1c2a9e-1111-4a5b-9c3d-000000000001\n";
const BETA_ID: &str = "x-stable-id: 3f1c2a9e-1111-4a5b-9c3d-000000000002\n";

#[test]
fn stamps_add_one_field_and_keep_the_rest() {
    let at = ["--at", "2026-12-14T09:00:00Z"];
    edit(
        "stamp-generated",
        &[
            "stamp-generated",
            "notes/alpha.md",
            "--by",
            "human:alice",
            at[0],
            at[1],
        ],
        "notes/alpha.md",
        "Stamped generated on {}/notes/alpha.md\n",
        ALPHA_ID,
        &format!("{ALPHA_ID}generated:\n  by: human:alice\n  at: 2026-12-14 09:00:00+00:00\n"),
    );
    // The writer's own UTC offset is kept.
    let at = ["--at", "2026-12-14T09:00:00+01:00"];
    edit(
        "stamp-verified",
        &[
            "stamp-verified",
            "notes/alpha.md",
            "--by",
            "process:nightly",
            at[0],
            at[1],
        ],
        "notes/alpha.md",
        "Appended verified event to {}/notes/alpha.md\n",
        ALPHA_ID,
        &format!("{ALPHA_ID}verified:\n- by: process:nightly\n  at: 2026-12-14 09:00:00+01:00\n"),
    );
    edit(
        "stamp-stale-after",
        &[
            "stamp-stale-after",
            "notes/alpha.md",
            "--stale-after",
            "2027-06-30",
        ],
        "notes/alpha.md",
        "Stamped stale_after on {}/notes/alpha.md\n",
        ALPHA_ID,
        &format!("{ALPHA_ID}stale_after: 2027-06-30\n"),
    );
    edit(
        "stamp-status",
        &["stamp-status", "beta.md", "--status", "stable"],
        "beta.md",
        "Stamped status on {}/beta.md\n",
        "status: draft\n",
        "status: stable\n",
    );
}

#[test]
fn source_add_records_the_given_fields() {
    let resource = "https://example.com/beta";
    let named = ["--id", "beta-src", "--title", "Beta source"];
    edit(
        "source-add",
        &[
            &["source-add", "beta.md", "--resource", resource],
            &named[..],
        ]
        .concat(),
        "beta.md",
        "Added sources entry to {}/beta.md\n",
        BETA_ID,
        &format!(
            "{BETA_ID}sources:\n- resource: {resource}\n  id: beta-src\n  title: Beta source\n"
        ),
    );
}

/// The log is newest first, so a later date goes above the existing one.
#[test]
fn log_append_puts_a_new_date_on_top() {
    edit(
        "log-append",
        &["log-append", "Added the beta note.", "--date", "2026-12-14"],
        "log.md",
        "Appended entry to {}/log.md\n",
        "## 2026-12-10\n",
        "## 2026-12-14\n* Added the beta note.\n\n## 2026-12-10\n",
    );
}

/// The file moves byte for byte, and the one link to it follows, fragment kept.
#[test]
fn move_rewrites_links_to_the_moved_note() {
    let (root, stdout) = write(
        "move-links",
        &["move", "notes/alpha.md", "archive/alpha.md"],
        "Moved {}/notes/alpha.md to {}/archive/alpha.md; \
         updated 1 referring file(s), regenerated 0 index(es)\n",
        |tree| {
            let alpha = tree.remove(Path::new("notes/alpha.md")).unwrap();
            tree.insert("archive/alpha.md".into(), alpha);
            let beta = tree.get_mut(Path::new("beta.md")).unwrap();
            *beta = beta.replace("(notes/alpha.md#alpha)", "(archive/alpha.md#alpha)");
        },
    );
    let got: Value = serde_json::from_str(&stdout).unwrap();
    let want = json!({
        "bundle": "demo", "source": root.join("notes/alpha.md"),
        "dest": root.join("archive/alpha.md"), "moved": true,
        "updated_files": [root.join("beta.md")], "regenerated_indexes": [],
    });
    assert_eq!(got, want);
}

/// An index groups concepts by type, then lists subdirectories. Only the root
/// one declares `okf_version`. `log.md` is reserved, so it is left out.
#[test]
fn index_lists_concepts_and_recurses_on_request() {
    let root_index = "---\nokf_version: '0.3'\n---\n# Concept\n\n* [Beta](beta.md)\n\n\
                      # Subdirectories\n\n* [notes](notes/)\n";
    let notes_index = "# Concept\n\n* [Alpha](alpha.md) - The first note.\n";
    let wrote = "Wrote index.md for bundle 'demo': 1 entries, 0 problems, 0 scan errors\n";
    let result = |root: &Path, dir: &str, reserved: Value| {
        json!({
            "path": root.join(dir).join("index.md"), "entries": 1, "problems": [],
            "scan_problems": [], "excluded_reserved_files": reserved, "write_conflict": null,
        })
    };
    let log = |root: &Path| json!([{"path": root.join("log.md"), "filename": "log.md"}]);

    let (root, stdout) = write("index", &["index"], wrote, |tree| {
        tree.insert("index.md".into(), root_index.into());
    });
    let got: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(got, result(&root, "", log(&root)));

    let stderr = wrote.to_string()
        + "Wrote index.md for bundle 'demo' at 'notes': 1 entries, 0 problems, 0 scan errors\n";
    let (root, stdout) = write("recurse", &["index", "--recurse"], &stderr, |tree| {
        tree.insert("index.md".into(), root_index.into());
        tree.insert("notes/index.md".into(), notes_index.into());
    });
    let got: Value = serde_json::from_str(&stdout).unwrap();
    let want = json!([
        result(&root, "", log(&root)),
        result(&root, "notes", json!([]))
    ]);
    assert_eq!(got, want);
}

/// okf-rs has no repair plugins, so a broken link is reported, never guessed at.
#[test]
fn graph_repair_reports_and_writes_nothing() {
    let stderr = "Resolved 0 link(s), 1 unresolved\n";
    let (root, stdout) = write("repair", &["graph-repair"], stderr, |_| {});
    let got: Value = serde_json::from_str(&stdout).unwrap();
    let want = json!({
        "bundle": "demo", "updated_files": [], "resolved_links": [],
        "unresolved_links": [{"reason": "no-plugin-registered", "link": {
            "source_concept_id": "notes/alpha", "source_path": root.join("notes/alpha.md"),
            "text": "Missing", "target": "missing.md", "title": null,
            "target_path": root.join("notes/missing.md"), "target_concept_id": "notes/missing",
        }}],
    });
    assert_eq!(got, want);
}

/// A stable ID never changes once set, even with `--write`.
#[test]
fn stable_id_returns_the_existing_id() {
    let args = ["stable-id", "notes/alpha", "--write"];
    let (_, stdout) = write("stable-id", &args, "", |_| {});
    assert_eq!(stdout, "3f1c2a9e-1111-4a5b-9c3d-000000000001\n");
}

#[test]
fn move_creates_destination_parent_only_when_applied() {
    let root = bundle("read", "move-dirs");

    let args = ["move", "notes/alpha.md", "archive/nested/alpha.md"];
    let mut dry_args = args.to_vec();
    dry_args.push("--dry-run");
    let dry = okf(&root, &dry_args);
    assert!(
        dry.status.success(),
        "{}",
        String::from_utf8_lossy(&dry.stderr)
    );
    assert!(!root.join("archive").exists());
    assert!(root.join("notes/alpha.md").is_file());

    let moved = okf(&root, &args);
    assert!(
        moved.status.success(),
        "{}",
        String::from_utf8_lossy(&moved.stderr)
    );
    assert!(root.join("archive/nested/alpha.md").is_file());
    assert!(!root.join("notes/alpha.md").exists());
}

#[test]
fn writers_are_idempotent_and_valid() {
    let cases: &[(&str, &[&str])] = &[
        (
            "generated",
            &[
                "stamp-generated",
                "notes/alpha.md",
                "--by",
                "human:russell",
                "--at",
                "2026-12-10T13:00:00Z",
            ],
        ),
        (
            "verified",
            &[
                "stamp-verified",
                "notes/alpha.md",
                "--by",
                "process:ci",
                "--at",
                "2026-12-10T14:00:00+01:00",
            ],
        ),
        (
            "status",
            &["stamp-status", "notes/beta.md", "--status", "deprecated"],
        ),
        (
            "stale",
            &[
                "stamp-stale-after",
                "notes/gamma.md",
                "--stale-after",
                "2027-01-01",
            ],
        ),
        (
            "source",
            &[
                "source-add",
                "notes/alpha.md",
                "--resource",
                "https://x.y/z: a",
                "--id",
                "s1",
                "--title",
                "A: b",
                "--author",
                "human:r",
                "--usage-count",
                "3",
                "--last-modified",
                "2026-01-02",
            ],
        ),
        (
            "source-min",
            &[
                "source-add",
                "notes/beta.md",
                "--resource",
                "notes/gamma.md",
            ],
        ),
        ("repair", &["graph-repair"]),
        ("index", &["index", "--recurse"]),
    ];
    for (name, args) in cases {
        let root = bundle("read", &format!("rerun-{name}"));
        let before = snapshot(&root);

        let first = okf(&root, args);
        assert!(
            first.status.success(),
            "{name}: {}",
            String::from_utf8_lossy(&first.stderr)
        );
        let after_first = snapshot(&root);
        // graph-repair has nothing to repair in the clean fixture.
        if *name != "repair" {
            assert_ne!(before, after_first, "{name}: first run changed nothing");
        }

        let second = okf(&root, args);
        assert!(
            second.status.success(),
            "{name} rerun: {}",
            String::from_utf8_lossy(&second.stderr)
        );
        assert_eq!(
            after_first,
            snapshot(&root),
            "{name}: second run changed files"
        );

        let check = okf(&root, &["validate"]);
        assert!(
            check.status.success(),
            "{name}: invalid after write: {}",
            String::from_utf8_lossy(&check.stdout)
        );
    }
}
