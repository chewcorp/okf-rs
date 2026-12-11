//! `serve`: read-only localhost HTTP for one bundle, with okf-core's deny
//! rules and its `/.okf/` browser adapter.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::time::Duration;

use globset::GlobSet;

use crate::config::{Bundle, Config};
use crate::md::unquote;
use crate::paths::{rel_posix, resolve};
use crate::scan;

const ASSETS: &[(&str, &[u8])] = &[
    ("/.okf/index.html", include_bytes!("../web/index.html")),
    ("/.okf/adapter.js", include_bytes!("../web/adapter.js")),
    ("/.okf/okf.css", include_bytes!("../web/okf.css")),
    ("/.okf/VENDORED.md", include_bytes!("../web/VENDORED.md")),
    (
        "/.okf/vendor/js-yaml.min.js",
        include_bytes!("../web/vendor/js-yaml.min.js"),
    ),
    (
        "/.okf/vendor/markdown-it-anchor.min.js",
        include_bytes!("../web/vendor/markdown-it-anchor.min.js"),
    ),
    (
        "/.okf/vendor/markdown-it.min.js",
        include_bytes!("../web/vendor/markdown-it.min.js"),
    ),
    (
        "/.okf/vendor/mermaid.min.js",
        include_bytes!("../web/vendor/mermaid.min.js"),
    ),
];

pub struct Rules {
    root: PathBuf,
    include: GlobSet,
    bundle: Bundle,
    cache_dir: Option<PathBuf>,
    config_path: Option<PathBuf>,
}

impl Rules {
    pub fn new(bundle: &Bundle, cfg: &Config) -> Self {
        Rules {
            root: bundle.bundle_root.clone(),
            include: scan::glob_set(&bundle.include),
            bundle: bundle.clone(),
            cache_dir: bundle.okf_cache_dir.as_deref().map(resolve),
            config_path: cfg.config_path.as_deref().map(resolve),
        }
    }

    /// Dot-segments and `fleeting` are denied at any depth.
    fn hard_denied(rel: &str) -> bool {
        rel.split('/')
            .any(|p| p.starts_with('.') || p == "fleeting")
    }

    /// The root-relative path a resolved file may be served as, if any.
    fn served_rel(&self, resolved: &Path) -> Option<String> {
        let rel = rel_posix(resolved, &self.root)?;
        if Self::hard_denied(&rel)
            || self
                .cache_dir
                .as_ref()
                .is_some_and(|c| resolved.starts_with(c))
            || self.config_path.as_deref() == Some(resolved)
        {
            return None;
        }
        Some(rel)
    }

    fn permitted(&self, rel: &str) -> bool {
        self.include.is_match(rel) && !scan::is_excluded(rel, &self.bundle)
    }

    /// Resolve a request path to a candidate inside the root, or `None`.
    fn candidate(&self, decoded: &str) -> Option<(PathBuf, String)> {
        let parts: Vec<&str> = decoded
            .split('/')
            .filter(|p| !p.is_empty() && *p != ".")
            .collect();
        if parts
            .iter()
            .any(|p| *p == ".." || p.contains('\\') || p.contains('\0'))
        {
            return None;
        }
        if Self::hard_denied(&parts.join("/")) {
            return None;
        }
        let candidate = resolve(&parts.iter().fold(self.root.clone(), |p, s| p.join(s)));
        let rel = self.served_rel(&candidate)?;
        Some((candidate, rel))
    }

    /// Root-relative request paths the server would serve.
    fn files(&self) -> Vec<String> {
        let mut out: Vec<String> = walkdir::WalkDir::new(&self.root)
            .min_depth(1)
            .into_iter()
            // Skip denied subtrees (.git, fleeting/) instead of walking them.
            .filter_entry(|e| !Self::hard_denied(&e.file_name().to_string_lossy()))
            .filter_map(Result::ok)
            .filter(|e| e.path().is_file())
            .filter_map(|e| {
                let req = rel_posix(e.path(), &self.root)?;
                if Self::hard_denied(&req) {
                    return None;
                }
                let rel = self.served_rel(&resolve(e.path()))?;
                (self.permitted(&rel) && std::fs::File::open(e.path()).is_ok()).then_some(req)
            })
            .collect();
        out.sort_by(|a, b| a.split('/').cmp(b.split('/')));
        out
    }
}

pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
    /// A served file and its length, streamed in place of `body`.
    pub file: Option<(std::fs::File, u64)>,
}

fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        301 => "Moved Permanently",
        404 => "Not Found",
        403 => "Forbidden",
        405 => "Method Not Allowed",
        _ => "Bad Request",
    }
}

fn content_type(path: &str) -> &'static str {
    let ext = path
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "md" | "markdown" => "text/markdown; charset=utf-8",
        "html" | "htm" => "text/html",
        "css" => "text/css",
        "js" => "text/javascript",
        "json" => "application/json",
        "txt" => "text/plain",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn ok(body: Vec<u8>, ty: &str) -> Response {
    Response {
        status: 200,
        headers: vec![("Content-Type", ty.to_string())],
        body,
        file: None,
    }
}

fn status(code: u16) -> Response {
    Response {
        status: code,
        headers: vec![],
        body: vec![],
        file: None,
    }
}

/// Answer one request. HEAD gets the GET headers; the caller drops the body.
pub fn respond(rules: &Rules, method: &str, target: &str) -> Response {
    if method != "GET" && method != "HEAD" {
        let mut r = status(405);
        r.headers.push(("Allow", "GET, HEAD".into()));
        return r;
    }
    let (url_path, query) = target.split_once('?').unwrap_or((target, ""));
    let url_path = url_path.split('#').next().unwrap_or("");
    let decoded = unquote(url_path);
    if decoded == "/.okf/files.json" {
        let body = serde_json::to_vec(&rules.files()).unwrap_or_default();
        return ok(body, "application/json");
    }
    let asset_key = if decoded == "/.okf/" {
        "/.okf/index.html"
    } else {
        decoded.as_str()
    };
    if let Some((name, bytes)) = ASSETS.iter().find(|(k, _)| *k == asset_key) {
        return ok(bytes.to_vec(), content_type(name));
    }
    let Some((mut candidate, rel)) = rules.candidate(&decoded) else {
        return status(404);
    };
    if candidate.is_dir() {
        if !url_path.ends_with('/') {
            let mut r = status(301);
            let q = if query.is_empty() {
                String::new()
            } else {
                format!("?{query}")
            };
            // A leading `//` would make the Location scheme-relative (another host).
            let path = url_path.trim_start_matches('/');
            r.headers.push(("Location", format!("/{path}/{q}")));
            return r;
        }
        let index = resolve(&candidate.join("index.md"));
        match rules.served_rel(&index) {
            Some(r) if index.is_file() && rules.permitted(&r) => candidate = index,
            _ => return status(404),
        }
    } else if !candidate.is_file() || !rules.permitted(&rel) {
        return status(404);
    }
    let opened = std::fs::File::open(&candidate).and_then(|f| Ok((f.metadata()?.len(), f)));
    match opened {
        Ok((len, f)) => Response {
            file: Some((f, len)),
            ..ok(vec![], content_type(&candidate.to_string_lossy()))
        },
        Err(_) => status(404),
    }
}

/// Blocks DNS rebinding: a browser sends the attacker's domain as Host, so
/// only `localhost` and IP literals are served.
fn host_allowed(host: &str) -> bool {
    let name = match host.strip_prefix('[') {
        Some(rest) => rest.split(']').next().unwrap_or(""),
        None => host.rsplit_once(':').map_or(host, |(h, _)| h),
    };
    name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::IpAddr>().is_ok()
}

fn handle(rules: &Rules, stream: TcpStream) -> std::io::Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.set_write_timeout(Some(Duration::from_secs(30)))?;
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let mut host_ok = true;
    let mut header = String::new();
    while reader.read_line(&mut header)? > 2 {
        if let Some((k, v)) = header.split_once(':')
            && k.eq_ignore_ascii_case("host")
        {
            host_ok = host_allowed(v.trim());
        }
        header.clear();
    }
    let mut it = line.split_whitespace();
    let (Some(method), Some(target)) = (it.next(), it.next()) else {
        return Ok(());
    };
    let mut r = if host_ok {
        respond(rules, method, target)
    } else {
        Response {
            status: 403,
            headers: vec![("Content-Type", "text/plain; charset=utf-8".into())],
            body: b"403 Forbidden\n".to_vec(),
            file: None,
        }
    };
    if r.status == 404 {
        r.body = b"404 Not Found\n".to_vec();
        r.headers
            .push(("Content-Type", "text/plain; charset=utf-8".into()));
    }
    let mut out = stream;
    let mut head = format!("HTTP/1.1 {} {}\r\n", r.status, reason(r.status));
    for (k, v) in &r.headers {
        head.push_str(&format!("{k}: {v}\r\n"));
    }
    head.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n",
        r.file.as_ref().map_or(r.body.len() as u64, |(_, len)| *len)
    ));
    out.write_all(head.as_bytes())?;
    if method != "HEAD" {
        match &r.file {
            Some((f, len)) => {
                std::io::copy(&mut f.take(*len), &mut out)?;
            }
            None => out.write_all(&r.body)?,
        }
    }
    out.flush()
}

pub fn bind(bundle: &Bundle, host: &str, port: u16) -> Result<TcpListener, String> {
    if !bundle.bundle_root.is_dir() {
        return Err(format!(
            "Bundle root does not exist: {}",
            bundle.bundle_root.display()
        ));
    }
    TcpListener::bind((host, port)).map_err(|e| {
        let host = url_host(host);
        format!("Cannot listen on http://{host}:{port}/: {e}")
    })
}

/// `host` as it goes in a URL: an IPv6 literal needs brackets.
pub fn url_host(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

pub fn serve(listener: TcpListener, rules: Rules) {
    let rules = std::sync::Arc::new(rules);
    for stream in listener.incoming().flatten() {
        let rules = rules.clone();
        std::thread::spawn(move || {
            let _ = handle(&rules, stream);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every deny case in okf-core's README `okf serve` section.
    #[test]
    fn deny_rules() {
        let dir = std::env::temp_dir().join(format!("okf-rs-serve-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for f in [
            "notes/a.md",
            "notes/index.md",
            "fleeting/f.md",
            "notes/fleeting/g.md",
            ".git/config.md",
            "notes/.hidden.md",
            ".okf-cache/c.md",
            "notes/data.txt",
            "drafts/d.md",
            "nodir/x.md",
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        }
        std::fs::write(
            dir.join("okf-core.toml"),
            "[defaults]\nexclude = [\"drafts/*\"]\n[bundles.default]\nbundle_root = \".\"\nokf_cache_dir = \"cache\"\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("cache")).unwrap();
        std::fs::write(dir.join("cache/k.md"), "x").unwrap();
        let outside = dir.with_extension("outside.md");
        std::fs::write(&outside, "secret").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, dir.join("notes/link.md")).unwrap();

        let cfg = crate::config::load(Some(dir.join("okf-core.toml").to_str().unwrap())).unwrap();
        let rules = Rules::new(cfg.bundle("default").unwrap(), &cfg);
        let get = |p: &str| respond(&rules, "GET", p).status;

        assert_eq!(get("/notes/a.md"), 200);
        assert_eq!(get("/notes/"), 200, "directory serves its index.md");
        assert_eq!(get("/notes"), 301);
        assert_eq!(get("/nodir/"), 404, "no listing without index.md");
        assert_eq!(get("/.okf/"), 200);
        assert_eq!(get("/.okf/files.json"), 200);
        for denied in [
            "/fleeting/f.md",
            "/notes/fleeting/g.md",
            "/.git/config.md",
            "/notes/.hidden.md",
            "/.okf-cache/c.md",
            "/cache/k.md",
            "/okf-core.toml",
            "/notes/data.txt",
            "/drafts/d.md",
            "/../outside.md",
            "/notes/%2e%2e/%2e%2e/outside.md",
            "/notes/..%2f..%2foutside.md",
            "/notes/a.md%00",
            "/missing.md",
            "/.okf/../notes/a.md",
        ] {
            assert_eq!(get(denied), 404, "{denied}");
        }
        #[cfg(unix)]
        assert_eq!(get("/notes/link.md"), 404, "symlink out of the root");
        for method in ["POST", "PUT", "DELETE", "PATCH"] {
            assert_eq!(respond(&rules, method, "/notes/a.md").status, 405);
        }
        let served = respond(&rules, "GET", "/notes/a.md");
        let (_, len) = served.file.expect("file is streamed, not buffered");
        assert!(served.body.is_empty() && len > 0);
        let moved = respond(&rules, "GET", "//notes");
        assert_eq!(moved.status, 301);
        assert!(moved.headers.contains(&("Location", "/notes/".to_string())));
        let files: Vec<String> =
            serde_json::from_slice(&respond(&rules, "GET", "/.okf/files.json").body).unwrap();
        assert_eq!(
            files,
            ["notes/a.md", "notes/index.md", "nodir/x.md"]
                .map(String::from)
                .iter()
                .cloned()
                .collect::<std::collections::BTreeSet<_>>()
                .into_iter()
                .collect::<Vec<_>>()
        );
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(&outside);
    }

    #[test]
    fn url_hosts() {
        assert_eq!(url_host("::1"), "[::1]");
        assert_eq!(url_host("127.0.0.1"), "127.0.0.1");
        assert_eq!(url_host("localhost"), "localhost");
    }

    #[test]
    fn host_header_rules() {
        for ok in [
            "localhost:8080",
            "127.0.0.1:8080",
            "[::1]:8080",
            "192.168.1.5",
            "LOCALHOST",
        ] {
            assert!(host_allowed(ok), "{ok}");
        }
        for bad in ["evil.example:8080", "localhost.evil.example", ""] {
            assert!(!host_allowed(bad), "{bad}");
        }
    }
}
