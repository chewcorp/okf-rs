//! `okf pull` against small git repositories made here, so every expected file
//! and commit is one the test itself committed.
#![cfg(unix)]

#[allow(dead_code)]
mod common;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;

use common::{okf, run, snapshot};
use serde_json::Value;

const NOTE: &str = "---\ntype: Note\ntitle: Alpha\n---\nAlpha about herons.\n";

/// A project whose bundle `notes` comes from `bundles/gold` of `../upstream`.
struct Setup {
    upstream: PathBuf,
    project: PathBuf,
}

impl Setup {
    fn new(tag: &str) -> Setup {
        let base = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("pull-{tag}"));
        let _ = fs::remove_dir_all(&base);
        let (upstream, project) = (base.join("upstream"), base.join("project"));
        fs::create_dir_all(upstream.join("bundles/gold/sub")).unwrap();
        fs::create_dir_all(&project).unwrap();
        let s = Setup { upstream, project };
        s.git(&["init", "--quiet", "--initial-branch=main"]);
        fs::write(s.upstream.join("outside.md"), "not selected\n").unwrap();
        s.write("a.md", NOTE);
        // Bytes git could convert on checkout: CRLF, and a keyword.
        s.write(".gitattributes", "*.md text eol=lf ident\n");
        s.write("sub/b.md", "---\ntype: Note\n---\n$Id$\r\n");
        s.config("subpath = \"bundles/gold\"");
        s
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args(["-c", "core.safecrlf=false"])
            .args(args)
            .current_dir(&self.upstream)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn write(&self, rel: &str, text: &str) {
        fs::write(self.upstream.join("bundles/gold").join(rel), text).unwrap();
    }

    fn commit(&self) -> String {
        self.git(&["add", "-A"]);
        self.git(&["commit", "--quiet", "-m", "change"]);
        self.git(&["rev-parse", "HEAD"])
    }

    fn config(&self, source: &str) {
        let text = format!(
            "[bundles.notes]\nbundle_root = \"notes\"\nokf_cache_dir = \".okf-cache\"\n\
             [bundles.notes.source]\nurl = \"../upstream\"\n{source}\n"
        );
        fs::write(self.project.join("okf-core.toml"), text).unwrap();
    }

    fn notes(&self) -> PathBuf {
        self.project.join("notes")
    }

    fn pull(&self, commit: &str, changed: bool) {
        let state = if changed { "Pulled" } else { "Nothing new for" };
        let stderr = format!("{state} bundle 'notes' at commit {commit}\n");
        let out = run(&self.project, &["pull", "--bundle", "notes"], 0, &stderr);
        let out: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(
            (&out["commit"], &out["changed"]),
            (&commit.into(), &changed.into())
        );
        let lock = fs::read(self.notes().join(".okf.lock")).unwrap();
        let lock: Value = serde_json::from_slice(&lock).unwrap();
        assert_eq!(lock["commit"], commit);
    }

    /// The pull fails, says why, and leaves the project as it was.
    fn refused(&self, code: i32, why: &str) {
        let before = snapshot(&self.project);
        let out = okf(&self.project, &["pull", "--bundle", "notes"]);
        let err = String::from_utf8(out.stderr).unwrap();
        assert_eq!(out.status.code(), Some(code), "{err}");
        assert!(err.contains(why), "{err}");
        assert_eq!(before, snapshot(&self.project), "{why}");
        // Nor is a temporary folder left behind.
        let left = fs::read_dir(&self.project).unwrap();
        let left: Vec<_> = left.map(|e| e.unwrap().file_name()).collect();
        assert!(
            left.iter().all(|n| n == "notes" || n == "okf-core.toml"),
            "{left:?}"
        );
    }
}

#[test]
fn pull_copies_the_committed_bytes_and_follows_the_source() {
    let s = Setup::new("copy");
    let first = s.commit();
    s.pull(&first, true);
    // Exactly the selected files, with the bytes git stored for that commit.
    let mut got = snapshot(&s.notes());
    got.remove(Path::new(".okf.lock")).unwrap();
    let names: Vec<_> = got.keys().map(|p| p.to_str().unwrap()).collect();
    assert_eq!(names, [".gitattributes", "a.md", "sub/b.md"]);
    assert_eq!(got[Path::new("a.md")], NOTE);
    // `eol=lf` made git store LF; `$Id$` must not be expanded.
    assert_eq!(got[Path::new("sub/b.md")], "---\ntype: Note\n---\n$Id$\n");

    // A search cache inside the copy isn't a change to it.
    let search = okf(&s.project, &["search", "herons", "--bundle", "notes"]);
    assert!(String::from_utf8(search.stdout).unwrap().contains("a.md"));
    let modified = |p: &Path| fs::metadata(p).unwrap().modified().unwrap();
    let before = (modified(&s.project), modified(&s.notes()));
    s.pull(&first, false);
    assert_eq!(before, (modified(&s.project), modified(&s.notes())));

    fs::remove_file(s.upstream.join("bundles/gold/sub/b.md")).unwrap();
    s.write("c.md", NOTE);
    let second = s.commit();
    s.pull(&second, true);
    assert!(s.notes().join("c.md").exists() && !s.notes().join("sub").exists());
}

#[test]
fn ref_can_be_a_branch_a_tag_or_a_commit() {
    let s = Setup::new("refs");
    let first = s.commit();
    s.git(&["tag", "-a", "v1", "-m", "v1"]);
    s.write("a.md", "second\n");
    let second = s.commit();
    for (name, commit) in [("v1", &first), ("main", &second), (&first, &first)] {
        s.config(&format!("ref = \"{name}\"\nsubpath = \"bundles/gold/\""));
        s.pull(commit, true);
        s.pull(commit, false);
    }
    s.config("ref = \"gone\"");
    s.refused(1, "the source has no ref 'gone'");
}

/// A stand-in `git` that fails at one step and otherwise runs the real one.
#[test]
fn a_failure_at_any_git_step_leaves_the_earlier_copy() {
    let s = Setup::new("fail");
    let first = s.commit();
    s.pull(&first, true);
    s.write("a.md", "second\n");
    let second = s.commit();
    let before = snapshot(&s.project);
    let bin = s.upstream.with_file_name("bin");
    fs::create_dir(&bin).unwrap();
    let path = std::env::var("PATH").unwrap();
    for step in ["ls-remote", "init", "fetch", "rev-parse", "read-tree"] {
        // It does the work first, so a half-finished step is covered too.
        let text = format!(
            "#!/bin/sh\nPATH='{path}' git \"$@\" || exit\n\
             for a; do [ \"$a\" = {step} ] && echo broke >&2 && exit 1; done\nexit 0\n"
        );
        fs::write(bin.join("git"), text).unwrap();
        fs::set_permissions(bin.join("git"), fs::Permissions::from_mode(0o755)).unwrap();
        let out = Command::new(env!("CARGO_BIN_EXE_okf"))
            .args(["pull", "--bundle", "notes"])
            .current_dir(&s.project)
            .env("PATH", &bin)
            .output()
            .unwrap();
        assert_eq!(out.status.code(), Some(1), "{step}");
        assert_eq!(out.stderr, b"Pull failed: git: broke\n", "{step}");
        assert_eq!(before, snapshot(&s.project), "{step}");
    }
    s.pull(&second, true);
}

#[test]
fn pull_never_replaces_files_it_did_not_create() {
    let s = Setup::new("mine");
    let first = s.commit();
    fs::create_dir(s.notes()).unwrap();
    fs::write(s.notes().join("mine.md"), "mine\n").unwrap();
    s.refused(1, "has files that pull didn't create");
    fs::remove_file(s.notes().join("mine.md")).unwrap();
    s.pull(&first, true);

    s.write("a.md", "second\n");
    s.commit();
    fs::write(s.notes().join("mine.md"), "mine\n").unwrap();
    s.refused(1, "has changed since the last pull");
    fs::remove_file(s.notes().join("mine.md")).unwrap();
    fs::write(s.notes().join("a.md"), "edited\n").unwrap();
    s.refused(1, "has changed since the last pull");
}

#[test]
fn a_subpath_or_link_that_leads_outside_is_refused() {
    let s = Setup::new("outside");
    let first = s.commit();
    for bad in [
        "../upstream",
        "bundles/../..",
        "/etc",
        "a//b",
        ".",
        "a\\\\b",
    ] {
        s.config(&format!("subpath = \"{bad}\""));
        s.refused(2, "must be a relative path inside the source");
    }
    s.config("subpath = \"bundles/gold\"");
    s.pull(&first, true);
    let gold = s.upstream.join("bundles/gold");
    symlink("..", gold.join("sub/up")).unwrap();
    // `up` stays inside, but `up/..` is the folder above the bundle. `../repo` is
    // there during the check, so these links lead to a real file outside.
    // `../tree` must not match a temporary folder that the bundle is moved out of.
    for target in [
        "/etc/passwd",
        "../repo/HEAD",
        "sub/up/../repo/HEAD",
        "../tree/a.md",
    ] {
        symlink(target, gold.join("link")).unwrap();
        s.commit();
        s.refused(1, "the link link in the source leads outside the bundle");
        fs::remove_file(gold.join("link")).unwrap();
    }
    symlink("a.md", gold.join("link")).unwrap();
    s.pull(&s.commit(), true);
    assert_eq!(fs::read_to_string(s.notes().join("link")).unwrap(), NOTE);
}
