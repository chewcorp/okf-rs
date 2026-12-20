//! Property test for the writers (CCP-1241): running a writer again on
//! okf-rs's own output changes nothing, and the result still validates.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const FIXTURE: &str = "tests/conformance/fixtures/t1-read";

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let dest = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &dest);
        } else {
            fs::copy(entry.path(), dest).unwrap();
        }
    }
}

fn snapshot(root: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name().is_some_and(|n| n == ".okf-cache") {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(
                    path.strip_prefix(root).unwrap().to_path_buf(),
                    fs::read(&path).unwrap(),
                );
            }
        }
    }
    out
}

fn okf(root: &Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_okf"))
        .args(args)
        .args(["--bundle", "demo"])
        .current_dir(root)
        .output()
        .unwrap()
}

#[test]
fn move_creates_destination_parent_only_when_applied() {
    let root = std::env::temp_dir().join(format!("okf-rs-move-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    copy_dir(Path::new(FIXTURE), &root);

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
    let _ = fs::remove_dir_all(&root);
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
    let base = std::env::temp_dir().join(format!("okf-rs-writers-{}", std::process::id()));
    for (name, args) in cases {
        let root = base.join(name);
        let _ = fs::remove_dir_all(&root);
        copy_dir(Path::new(FIXTURE), &root);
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
    let _ = fs::remove_dir_all(&base);
}
