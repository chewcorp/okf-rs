//! `okf pull`: copy a bundle from the git source named in the config.
//!
//! The lock is a file inside the copy, so one rename puts the notes and the
//! commit they came from in place together. It also records a checksum of the
//! files, so a copy that someone has edited is never replaced.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use walkdir::WalkDir;

use crate::config::{Bundle, Source};
use crate::paths::{display, rel_posix};

const LOCK: &str = ".okf.lock";

type Failure = (String, u8);

#[derive(Serialize, Deserialize)]
struct Lock {
    commit: String,
    subpath: Option<String>,
    /// Checksum of every pulled file, from `checksum`.
    sha256: String,
}

fn failed(what: &str) -> impl Fn(std::io::Error) -> Failure {
    move |e| (format!("Pull failed: could not {what}: {e}"), 1)
}

/// Returns the commit now in place, and whether that is a change.
pub fn pull(bundle: &Bundle, project_root: &Path) -> Result<(String, bool), Failure> {
    let Some(source) = &bundle.source else {
        let table = format!("[bundles.{}.source]", bundle.name);
        return Err((format!("Pull needs a {table} table in the config"), 2));
    };
    let subpath = source.subpath.as_deref().map(subpath).transpose()?;
    let root = &bundle.bundle_root;
    let installed = installed(bundle)?;
    // Beside the bundle root, so that the renames stay on one filesystem.
    let parent = root.parent().unwrap_or(root);
    let stage = parent.join(format!(".okf-pull-{}", uuid::Uuid::new_v4()));
    let git = Git {
        dir: stage.join("repo"),
        cwd: project_root,
    };
    let (name, commit) = resolve_ref(&git, source)?;
    if installed.is_some_and(|l| l.commit == commit && l.subpath == subpath) {
        return Ok((commit, false));
    }

    fs::create_dir_all(parent).map_err(failed("create the parent folder"))?;
    fs::create_dir(&stage).map_err(failed("create a temporary folder"))?;
    let result = fetch(&stage, &git, source, &name, subpath, bundle)
        .and_then(|commit| publish(&stage, bundle).map(|()| commit));
    let previous = stage.join("previous");
    if let Err((message, code)) = &result
        && previous.exists()
    {
        let kept = display(&previous);
        return Err((format!("{message}; the earlier copy is in {kept}"), *code));
    }
    let _ = fs::remove_dir_all(&stage);
    Ok((result?, true))
}

/// The subpath without a trailing slash, or an error if it isn't a plain
/// relative path.
fn subpath(raw: &str) -> Result<String, Failure> {
    let path = raw.trim_end_matches('/');
    if path.contains('\\') || path.split('/').any(|p| matches!(p, "" | "." | "..")) {
        let message = format!("Source subpath '{raw}' must be a relative path inside the source");
        return Err((message, 2));
    }
    Ok(path.to_string())
}

/// The lock of the copy at the bundle root, or `None` when nothing is there.
/// Anything `pull` didn't put there, or that changed since, is an error.
fn installed(bundle: &Bundle) -> Result<Option<Lock>, Failure> {
    let root = &bundle.bundle_root;
    let refuse = |why: &str| (format!("Pull refused: {} {why}", display(root)), 1);
    match root.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed("read the bundle root")(e)),
        Ok(meta) if !meta.is_dir() => return Err(refuse("is not a folder")),
        Ok(_) => {}
    }
    let (count, sha256) = checksum(root, bundle)?;
    let lock = match fs::read(root.join(LOCK)) {
        Err(e) if e.kind() == ErrorKind::NotFound && count == 0 => return Ok(None),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            return Err(refuse(
                "has files that pull didn't create; choose an empty or new bundle_root",
            ));
        }
        Err(e) => return Err(failed("read the lock")(e)),
        Ok(bytes) => serde_json::from_slice::<Lock>(&bytes)
            .map_err(|e| refuse(&format!("has an unreadable {LOCK}: {e}")))?,
    };
    if lock.sha256 != sha256 {
        return Err(refuse(
            "has changed since the last pull; move your changes elsewhere, delete the folder and pull again",
        ));
    }
    Ok(Some(lock))
}

/// Count and checksum the files under `root`, apart from the lock and the
/// search cache, which okf can rebuild.
fn checksum(root: &Path, bundle: &Bundle) -> Result<(usize, String), Failure> {
    let cache = bundle.okf_cache_dir.as_deref();
    let mut ours = vec![LOCK.to_string()];
    if let Some(dir) = cache.and_then(|dir| rel_posix(dir, &bundle.bundle_root)) {
        let db = format!("{dir}/okf-cache.db");
        let db = db.trim_start_matches('/');
        ours.extend(["", "-journal", "-wal", "-shm"].map(|s| format!("{db}{s}")));
    }
    let (mut count, mut all) = (0, Sha256::new());
    for entry in WalkDir::new(root).min_depth(1).sort_by_file_name() {
        let entry = entry.map_err(|e| failed("read the bundle root")(e.into()))?;
        let rel = rel_posix(entry.path(), root).unwrap_or_default();
        if entry.file_type().is_dir() || ours.contains(&rel) {
            continue;
        }
        let bytes = if entry.path_is_symlink() {
            fs::read_link(entry.path()).map(|t| t.into_os_string().into_encoded_bytes())
        } else {
            fs::read(entry.path())
        };
        let bytes = bytes.map_err(failed(&format!("read {rel}")))?;
        all.update([u8::from(entry.path_is_symlink())]);
        all.update(Sha256::digest(rel.as_bytes()));
        all.update(Sha256::digest(&bytes));
        count += 1;
    }
    let hex = all.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Ok((count, hex))
}

struct Git<'a> {
    /// Our own repository. It is named even before it exists, because git would
    /// otherwise use the settings and top folder of a repository around `cwd`.
    dir: PathBuf,
    /// Where a relative source path starts.
    cwd: &'a Path,
}

impl Git<'_> {
    fn run(&self, args: &[&str]) -> Result<String, Failure> {
        let mut command = Command::new("git");
        // A git hook exports these, and they would point git at the caller's
        // repository.
        #[rustfmt::skip]
        let exported = [
            "WORK_TREE", "INDEX_FILE", "OBJECT_DIRECTORY", "ALTERNATE_OBJECT_DIRECTORIES",
            "COMMON_DIR", "NAMESPACE", "SHALLOW_FILE",
        ];
        for name in exported {
            command.env_remove(format!("GIT_{name}"));
        }
        command.env("GIT_DIR", &self.dir).current_dir(self.cwd);
        let out = command.args(args).output().map_err(|e| {
            if e.kind() == ErrorKind::NotFound {
                ("Pull failed: it needs git on the PATH".to_string(), 1)
            } else {
                failed("run git")(e)
            }
        })?;
        if !out.status.success() {
            let stderr = String::from_utf8_lossy(&out.stderr);
            return Err((format!("Pull failed: git: {}", stderr.trim()), 1));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    }
}

/// The full name to fetch and the commit it points at now.
fn resolve_ref(git: &Git, source: &Source) -> Result<(String, String), Failure> {
    let names = match source.r#ref.as_deref() {
        None => vec!["HEAD".to_string()],
        Some(r) if r.len() == 40 && r.bytes().all(|b| b.is_ascii_hexdigit()) => {
            let commit = r.to_ascii_lowercase();
            return Ok((commit.clone(), commit));
        }
        Some(r) if r.starts_with("refs/") => vec![r.to_string()],
        Some(r) => vec![format!("refs/heads/{r}"), format!("refs/tags/{r}")],
    };
    let listing = git.run(&["ls-remote", "--", &source.url])?;
    let find = |name: &str| {
        let mut lines = listing.lines().filter_map(|l| l.split_once('\t'));
        lines
            .find(|(_, n)| *n == name)
            .map(|(id, _)| id.to_string())
    };
    for name in names {
        // An annotated tag also lists the commit it points at, as `<tag>^{}`.
        if let Some(commit) = find(&format!("{name}^{{}}")).or_else(|| find(&name)) {
            return Ok((name, commit));
        }
    }
    let wanted = source.r#ref.as_deref().unwrap_or("HEAD");
    Err((format!("Pull failed: the source has no ref '{wanted}'"), 1))
}

/// Where the fetched files go until they are moved into place. The name is
/// random, so no link in the source can name this folder and pass `check_links`.
fn tree_in(stage: &Path) -> PathBuf {
    stage.join(stage.file_name().unwrap_or_default())
}

/// Fetch into `tree_in(stage)`, check it, add its lock, and return its commit.
fn fetch(
    stage: &Path,
    git: &Git,
    source: &Source,
    name: &str,
    subpath: Option<String>,
    bundle: &Bundle,
) -> Result<String, Failure> {
    let tree = tree_in(stage);
    git.run(&["init", "--quiet", "--bare", "--template="])?;
    // The settings stop git tidying up in the background while we delete the
    // repository.
    #[rustfmt::skip]
    git.run(&[
        "-c", "maintenance.auto=false", "-c", "gc.auto=0",
        "fetch", "--quiet", "--depth=1", "--no-tags", "--no-recurse-submodules",
        "--", &source.url, name,
    ])?;
    // The branch may have moved since `resolve_ref`, so ask what we got.
    let commit = git.run(&["rev-parse", "--verify", "FETCH_HEAD^{commit}"])?;
    // Keep the committed bytes: no line-ending, keyword or filter conversion.
    fs::create_dir_all(git.dir.join("info")).map_err(failed("prepare the checkout"))?;
    let raw = "* -text -crlf -ident !filter !working-tree-encoding !eol\n";
    fs::write(git.dir.join("info/attributes"), raw).map_err(failed("prepare the checkout"))?;
    fs::create_dir(&tree).map_err(failed("prepare the checkout"))?;
    let selected = format!("{commit}:{}", subpath.as_deref().unwrap_or(""));
    let work_tree = format!("--work-tree={}", display(&tree));
    git.run(&[&work_tree, "read-tree", "--reset", "-u", &selected])?;
    check_links(&tree)?;

    let (_, sha256) = checksum(&tree, bundle)?;
    let lock = Lock {
        commit,
        subpath,
        sha256,
    };
    let text = serde_json::to_string_pretty(&lock).expect("a lock always serialises");
    // `create_new` fails if the source has a file of that name.
    fs::File::create_new(tree.join(LOCK))
        .and_then(|mut f| writeln!(f, "{text}"))
        .map_err(failed(&format!("write {LOCK}")))?;
    Ok(lock.commit)
}

/// Refuse a link that leads out of the tree, or that can't be followed.
fn check_links(tree: &Path) -> Result<(), Failure> {
    let real = fs::canonicalize(tree).map_err(failed("read the fetched files"))?;
    for entry in WalkDir::new(tree) {
        let entry = entry.map_err(|e| failed("read the fetched files")(e.into()))?;
        let inside = |p: PathBuf| p.starts_with(&real);
        if entry.path_is_symlink() && !fs::canonicalize(entry.path()).is_ok_and(inside) {
            let rel = rel_posix(entry.path(), tree).unwrap_or_default();
            let message = format!(
                "Pull refused: the link {rel} in the source leads outside the bundle, or nowhere"
            );
            return Err((message, 1));
        }
    }
    Ok(())
}

/// Swap the fetched tree in. If the swap fails, put the earlier copy back.
fn publish(stage: &Path, bundle: &Bundle) -> Result<(), Failure> {
    let (root, previous) = (&bundle.bundle_root, stage.join("previous"));
    // The fetch can take a while; the folder may have changed since it began.
    installed(bundle)?;
    if root.exists() {
        fs::rename(root, &previous).map_err(failed("move the earlier copy aside"))?;
    }
    fs::rename(tree_in(stage), root).map_err(|e| {
        // If this fails too, `pull` keeps `previous` and says where it is.
        let _ = fs::rename(&previous, root);
        failed("move the new copy into place")(e)
    })
}
