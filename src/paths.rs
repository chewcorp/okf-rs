//! Path helpers that match Python's `Path.resolve(strict=False)`.

use std::path::{Component, Path, PathBuf};

pub fn expand_user(path: &Path) -> PathBuf {
    let Ok(rest) = path.strip_prefix("~") else {
        return path.to_path_buf();
    };
    match std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        Some(home) => PathBuf::from(home).join(rest),
        None => path.to_path_buf(),
    }
}

/// Make `path` absolute, resolve symlinks for the part that exists, and fold
/// `.`/`..` lexically for the part that does not.
pub fn resolve(path: &Path) -> PathBuf {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir().unwrap_or_default().join(path)
    };
    if let Ok(real) = dunce_canonicalize(&absolute) {
        return real;
    }
    let normal = normalize(&absolute);
    // Canonicalize the longest existing ancestor, then re-append the rest.
    let mut existing = normal.as_path();
    let mut tail = Vec::new();
    while let Some(parent) = existing.parent() {
        tail.push(existing.file_name().unwrap_or_default().to_owned());
        existing = parent;
        if let Ok(real) = dunce_canonicalize(existing) {
            let mut out = real;
            out.extend(tail.iter().rev());
            return out;
        }
    }
    normal
}

/// `std::fs::canonicalize` without Windows' `\\?\` prefix.
fn dunce_canonicalize(path: &Path) -> std::io::Result<PathBuf> {
    let real = std::fs::canonicalize(path)?;
    #[cfg(windows)]
    {
        let s = real.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            if !stripped.starts_with("UNC\\") {
                return Ok(PathBuf::from(stripped));
            }
        }
    }
    Ok(real)
}

pub fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// Relative POSIX path of `path` under `root`, or `None` when outside it.
pub fn rel_posix(path: &Path, root: &Path) -> Option<String> {
    let rel = path.strip_prefix(root).ok()?;
    Some(
        rel.components()
            .map(|c| c.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/"),
    )
}

pub fn display(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
