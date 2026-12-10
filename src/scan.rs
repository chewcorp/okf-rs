//! Bundle scanning: which files are concepts, and their parsed frontmatter.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobSet, GlobSetBuilder};
use walkdir::WalkDir;

use crate::config::Bundle;
use crate::doc::{self, Frontmatter};
use crate::paths::{display, rel_posix, resolve};

#[derive(Debug, Clone)]
pub struct Entry {
    pub concept_id: String,
    pub path: PathBuf,
    pub content: String,
    pub body: String,
    pub frontmatter: Frontmatter,
}

#[derive(Debug, Clone)]
pub struct Problem {
    pub path: PathBuf,
    pub kind: &'static str,
    pub message: String,
}

#[derive(Debug, Default)]
pub struct Manifest {
    pub concepts: Vec<Entry>,
    pub problems: Vec<Problem>,
}

impl Manifest {
    pub fn get(&self, concept_id: &str) -> Option<&Entry> {
        self.concepts.iter().find(|e| e.concept_id == concept_id)
    }
}

pub fn glob_set(patterns: &[String]) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    for p in patterns {
        if let Ok(g) = GlobBuilder::new(p).literal_separator(true).build() {
            b.add(g);
        }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

/// Files matched by the include globs (pathlib `glob` semantics), before
/// resolution and exclusion. Yields `(relative posix path, path)`.
pub fn include_matches(root: &Path, bundle: &Bundle) -> Vec<(String, PathBuf)> {
    let set = glob_set(&bundle.include);
    WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_map(Result::ok)
        .filter_map(|e| {
            let rel = rel_posix(e.path(), root)?;
            set.is_match(&rel).then(|| (rel, e.into_path()))
        })
        .collect()
}

/// `PurePosixPath(rel).match(pattern)`: right-anchored, per component, and
/// `**` is a plain `*`.
pub fn is_excluded(rel: &str, bundle: &Bundle) -> bool {
    let parts: Vec<&str> = rel.split('/').collect();
    bundle.exclude.iter().any(|pattern| {
        let anchored = pattern.starts_with('/');
        let pat: Vec<&str> = pattern
            .trim_start_matches('/')
            .split('/')
            .filter(|s| !s.is_empty())
            .collect();
        if pat.is_empty() || pat.len() > parts.len() || (anchored && pat.len() != parts.len()) {
            return false;
        }
        pat.iter()
            .zip(&parts[parts.len() - pat.len()..])
            .all(|(p, part)| {
                let p = p.replace("**", "*");
                GlobBuilder::new(&p)
                    .literal_separator(true)
                    .build()
                    .map(|g| g.compile_matcher().is_match(part))
                    .unwrap_or(false)
            })
    })
}

/// Resolved, existing, in-root, non-excluded files the include globs match.
pub fn included_paths(root: &Path, bundle: &Bundle) -> Vec<PathBuf> {
    let paths: BTreeSet<String> = include_matches(root, bundle)
        .into_iter()
        .filter_map(|(_, p)| {
            let resolved = resolve(&p);
            if !resolved.is_file() {
                return None;
            }
            let rel = rel_posix(&resolved, root)?;
            (!is_excluded(&rel, bundle)).then(|| display(&resolved))
        })
        .collect();
    paths.into_iter().map(PathBuf::from).collect()
}

pub fn is_reserved(path: &Path, bundle: &Bundle) -> bool {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    bundle
        .reserved_filenames
        .iter()
        .any(|r| r.to_lowercase() == name)
}

pub fn scan(bundle: &Bundle) -> Manifest {
    let root = &bundle.bundle_root;
    if !root.is_dir() {
        return Manifest::default();
    }
    let mut m = Manifest::default();
    for path in included_paths(root, bundle) {
        if is_reserved(&path, bundle) {
            continue;
        }
        match scan_one(&path, root) {
            Ok(entry) => m.concepts.push(entry),
            Err((kind, message)) => m.problems.push(Problem {
                path,
                kind,
                message,
            }),
        }
    }
    if let Some(field) = &bundle.stable_id_field {
        stable_id_problems(&mut m, field, root);
    }
    m.concepts
        .sort_by(|a, b| (&a.concept_id, &a.path).cmp(&(&b.concept_id, &b.path)));
    m.problems
        .sort_by(|a, b| (&a.path, a.kind).cmp(&(&b.path, b.kind)));
    m
}

fn scan_one(path: &Path, root: &Path) -> Result<Entry, (&'static str, String)> {
    if path.extension().is_none_or(|e| e != "md") {
        return Err((
            "path-error",
            format!("Concept path must be a Markdown file: {}", path.display()),
        ));
    }
    let rel = rel_posix(path, root).unwrap_or_default();
    let concept_id = rel.strip_suffix(".md").unwrap_or(&rel).to_string();
    let bytes = std::fs::read(path).map_err(|e| ("read-error", e.to_string()))?;
    let content = String::from_utf8(bytes).map_err(|e| ("decode-error", e.to_string()))?;
    let document = doc::parse(&content).map_err(|e| ("parse-error", e))?;
    Ok(Entry {
        concept_id,
        path: path.to_path_buf(),
        body: document.body,
        frontmatter: document.frontmatter,
        content,
    })
}

fn stable_id_problems(m: &mut Manifest, field: &str, root: &Path) {
    let mut by_id: BTreeMap<String, Vec<PathBuf>> = BTreeMap::new();
    for e in &m.concepts {
        let id = e
            .frontmatter
            .get(field)
            .filter(|v| !v.is_null())
            .map(doc::py_str);
        match id.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
            Some(id) => by_id.entry(id).or_default().push(e.path.clone()),
            None => m.problems.push(Problem {
                path: e.path.clone(),
                kind: "stable-id-missing",
                message: format!("Missing required stable ID field '{field}'"),
            }),
        }
    }
    for (id, paths) in by_id.into_iter().filter(|(_, p)| p.len() > 1) {
        for path in &paths {
            let others: Vec<String> = paths
                .iter()
                .filter(|p| *p != path)
                .filter_map(|p| rel_posix(p, root))
                .collect();
            m.problems.push(Problem {
                path: path.clone(),
                kind: "stable-id-conflict",
                message: format!(
                    "Duplicate stable ID '{id}' shared with: {}",
                    others.join(", ")
                ),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundle(exclude: &[&str]) -> Bundle {
        Bundle {
            name: "t".into(),
            bundle_root: PathBuf::from("/x"),
            include: vec!["**/*.md".into()],
            exclude: exclude.iter().map(|s| s.to_string()).collect(),
            reserved_filenames: vec!["index.md".into(), "log.md".into()],
            listing_fields: vec![],
            okf_version: None,
            profile: None,
            directory_metadata_file: "_directory.yml".into(),
            okf_cache_dir: None,
            stable_id_field: None,
            source: None,
        }
    }

    #[test]
    fn exclude_matches_from_the_right() {
        let b = bundle(&["drafts/*", "*.tmp.md"]);
        assert!(is_excluded("drafts/a.md", &b));
        assert!(is_excluded("x/drafts/a.md", &b));
        assert!(is_excluded("a.tmp.md", &b));
        assert!(!is_excluded("drafts/sub/a.md", &b));
        assert!(!is_excluded("a.md", &b));
    }

    #[test]
    fn reserved_is_case_insensitive() {
        assert!(is_reserved(Path::new("/x/INDEX.md"), &bundle(&[])));
    }
}
