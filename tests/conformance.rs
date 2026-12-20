//! Runs the vendored okf-conformance corpus (see tests/conformance/README.md)
//! against this crate's `okf` binary.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use pulldown_cmark::{Event, Parser, TextMergeStream};
use serde_json::Value;

#[allow(dead_code)]
#[path = "../src/doc.rs"]
mod doc;

const TOKEN: &str = "{BUNDLE_ROOT}";

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/conformance")
}

fn copy_tree(from: &Path, to: &Path) {
    for entry in walkdir::WalkDir::new(from) {
        let entry = entry.unwrap();
        let dest = to.join(entry.path().strip_prefix(from).unwrap());
        if entry.file_type().is_dir() {
            fs::create_dir_all(&dest).unwrap();
        } else {
            fs::copy(entry.path(), &dest).unwrap();
        }
    }
}

/// Replace `root` with the token where the path component ends.
fn tokenize(text: &str, root: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(i) = rest.find(root) {
        let after = &rest[i + root.len()..];
        let boundary = after
            .chars()
            .next()
            .is_none_or(|c| !(c.is_alphanumeric() || "-_.~".contains(c)));
        out.push_str(&rest[..i]);
        out.push_str(if boundary { TOKEN } else { root });
        rest = after;
    }
    out.push_str(rest);
    out.replace(&format!("{TOKEN}\\"), &format!("{TOKEN}/"))
}

fn tokenize_json(v: Value, root: &str) -> Value {
    match v {
        Value::String(s) => Value::String(tokenize(&s, root)),
        Value::Array(a) => Value::Array(a.into_iter().map(|x| tokenize_json(x, root)).collect()),
        Value::Object(o) => Value::Object(
            o.into_iter()
                .map(|(k, x)| (tokenize(&k, root), tokenize_json(x, root)))
                .collect(),
        ),
        other => other,
    }
}

fn identity(f: &Value, key: &str) -> String {
    let path = f["path"].as_str().or(f["db_path"].as_str()).unwrap_or(key);
    let kind = match f.get("kind") {
        Some(k) => k.to_string(),
        None => format!("{}|{}", f["severity"], f["field"]),
    };
    format!("{path}\u{0}{kind}")
}

fn without_message(f: &Value) -> Value {
    let mut f = f.clone();
    if let Some(o) = f.as_object_mut() {
        o.remove("message");
    }
    f
}

fn multiset_eq(got: &[Value], want: &[Value], key: &str, at: &str) -> Result<(), String> {
    let group = |xs: &[Value]| {
        let mut m: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for x in xs {
            m.entry(identity(x, key))
                .or_default()
                .push(without_message(x));
        }
        m
    };
    let (g, w) = (group(got), group(want));
    if g.keys().ne(w.keys()) {
        return Err(format!(
            "{at}: finding identities differ\n got: {:?}\nwant: {:?}",
            g.keys().collect::<Vec<_>>(),
            w.keys().collect::<Vec<_>>()
        ));
    }
    for (id, wants) in &w {
        let mut gots = g[id].clone();
        if gots.len() != wants.len() {
            return Err(format!(
                "{at}: {} findings for {id:?}, want {}",
                gots.len(),
                wants.len()
            ));
        }
        for want in wants {
            let i = gots
                .iter()
                .position(|x| json_eq(x, want, "", at).is_ok())
                .ok_or_else(|| format!("{at}: no match for {want}"))?;
            gots.remove(i);
        }
    }
    Ok(())
}

fn json_eq(got: &Value, want: &Value, name: &str, at: &str) -> Result<(), String> {
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => {
            if g.keys().collect::<std::collections::BTreeSet<_>>() != w.keys().collect() {
                return Err(format!(
                    "{at}: keys differ: got {:?}, want {:?}",
                    g.keys().collect::<Vec<_>>(),
                    w.keys().collect::<Vec<_>>()
                ));
            }
            for (k, wv) in w {
                let path = format!("{at}.{k}");
                let gv = &g[k];
                match (k.as_str(), gv, wv) {
                    ("problems" | "cache_problems", Value::Array(ga), Value::Array(wa)) => {
                        multiset_eq(ga, wa, "", &path)?
                    }
                    ("findings", Value::Object(go), Value::Object(wo)) => {
                        if go.keys().collect::<std::collections::BTreeSet<_>>()
                            != wo.keys().collect()
                        {
                            return Err(format!(
                                "{path}: finding paths differ: got {:?}, want {:?}",
                                go.keys().collect::<Vec<_>>(),
                                wo.keys().collect::<Vec<_>>()
                            ));
                        }
                        for (fk, fv) in wo {
                            match (&go[fk], fv) {
                                (Value::Array(ga), Value::Array(wa)) => {
                                    multiset_eq(ga, wa, fk, &format!("{path}[{fk}]"))?
                                }
                                _ => return Err(format!("{path}[{fk}]: not arrays")),
                            }
                        }
                    }
                    _ => json_eq(gv, wv, k, &path)?,
                }
            }
            Ok(())
        }
        (Value::Array(g), Value::Array(w)) => {
            if g.len() != w.len() {
                return Err(format!("{at}: length {} != {}", g.len(), w.len()));
            }
            g.iter()
                .zip(w)
                .enumerate()
                .try_for_each(|(i, (a, b))| json_eq(a, b, name, &format!("{at}[{i}]")))
        }
        (Value::Number(g), Value::Number(w)) if matches!(name, "score" | "pagerank") => {
            let (g, w) = (g.as_f64().unwrap(), w.as_f64().unwrap());
            if (g - w).abs() <= 1e-6 {
                Ok(())
            } else {
                Err(format!("{at}: {g} not within 1e-6 of {w}"))
            }
        }
        (Value::Number(g), Value::Number(w)) => {
            if g.is_f64() == w.is_f64() && g.as_f64() == w.as_f64() {
                Ok(())
            } else {
                Err(format!("{at}: {g} != {w}"))
            }
        }
        _ if got == want => Ok(()),
        _ => Err(format!("{at}: got {got}, want {want}")),
    }
}

fn run_case(dir: &Path, case: &Value) -> Result<(), String> {
    let id = case["id"].as_str().unwrap();
    let tmp = std::env::temp_dir().join(format!("okf-rs-conformance-{}-{id}", std::process::id()));
    let _ = fs::remove_dir_all(&tmp);
    copy_tree(
        &corpus()
            .join("fixtures")
            .join(case["fixture"].as_str().unwrap()),
        &tmp,
    );
    let root_path = fs::canonicalize(&tmp).unwrap();
    let root = root_path.to_string_lossy().into_owned();
    let args: Vec<String> = case["argv"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a.as_str().unwrap().replace(TOKEN, &root))
        .collect();
    let out = Command::new(env!("CARGO_BIN_EXE_okf"))
        .args(&args)
        .current_dir(&root_path)
        .output()
        .unwrap();
    let result = compare_output(dir, case, &root, &out);
    let result = if case["tier"] == "T1" {
        result
    } else {
        let tree = check_writer_tree(dir, case, &root_path);
        match (result, tree) {
            (Err(cli), Err(tree)) => Err(format!("{cli}\n{tree}")),
            (cli, tree) => cli.and(tree),
        }
    };
    let _ = fs::remove_dir_all(&tmp);
    result
}

fn compare_output(
    dir: &Path,
    case: &Value,
    root: &str,
    out: &std::process::Output,
) -> Result<(), String> {
    let id = case["id"].as_str().unwrap();
    let code = out.status.code().unwrap_or(-1) as i64;
    if code != case["exit_code"].as_i64().unwrap() {
        return Err(format!(
            "{id}: exit {code}, want {}\nstderr: {}",
            case["exit_code"],
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stderr = tokenize(&String::from_utf8_lossy(&out.stderr), root);
    let want_err = fs::read_to_string(dir.join("stderr.txt")).unwrap();
    if stderr != want_err {
        return Err(format!(
            "{id}: stderr\n got: {stderr:?}\nwant: {want_err:?}"
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    let want_out = fs::read_to_string(dir.join("stdout.txt")).unwrap();
    match serde_json::from_str::<Value>(&want_out) {
        Ok(want) => {
            let got: Value = serde_json::from_str(&stdout)
                .map_err(|e| format!("{id}: stdout is not JSON: {e}"))?;
            json_eq(&tokenize_json(got, root), &want, "", id)
        }
        Err(_) if tokenize(&stdout, root) == want_out => Ok(()),
        Err(_) => Err(format!(
            "{id}: stdout\n got: {stdout:?}\nwant: {want_out:?}"
        )),
    }
}

fn check_writer_tree(dir: &Path, case: &Value, root: &Path) -> Result<(), String> {
    let id = case["id"].as_str().unwrap();
    if case["tree_after"] != "after" {
        return Err(format!("{id}: writer case must record an after tree"));
    }
    let want = dir.join("after");
    compare_trees(root, &want).map_err(|error| format!("{id}: {error}"))?;

    let argv = case["argv"].as_array().unwrap();
    let bundle = argv
        .windows(2)
        .find(|pair| pair[0] == "--bundle")
        .and_then(|pair| pair[1].as_str());
    let validate = |bin: &Path| {
        let mut command = Command::new(bin);
        command
            .args(["validate", "--config"])
            .arg(root.join("okf-core.toml"))
            .current_dir(root);
        if let Some(bundle) = bundle {
            command.args(["--bundle", bundle]);
        }
        let out = command.output().map_err(|error| format!("{id}: {error}"))?;
        if !out.status.success() {
            return Err(format!(
                "{id}: {} rejected the writer tree:\n{}\n{}",
                bin.display(),
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ));
        }
        Ok(())
    };
    validate(Path::new(env!("CARGO_BIN_EXE_okf")))?;
    if let Some(core) = std::env::var_os("OKF_CORE") {
        validate(Path::new(&core))?;
    }
    Ok(())
}

fn files(root: &Path) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for entry in walkdir::WalkDir::new(root)
        .into_iter()
        .filter_entry(|entry| entry.depth() != 1 || entry.file_name() != ".okf-cache")
    {
        let entry = entry.map_err(|error| error.to_string())?;
        if entry.file_type().is_file() {
            files.push(entry.path().strip_prefix(root).unwrap().to_owned());
        }
    }
    files.sort();
    Ok(files)
}

fn compare_trees(got: &Path, want: &Path) -> Result<(), String> {
    let actual = files(got)?;
    let expected = files(want)?;
    if actual != expected {
        return Err(format!("files {actual:?}, want {expected:?}"));
    }
    for path in expected {
        let read = |root: &Path| fs::read(root.join(&path)).map_err(|err| err.to_string());
        let actual = read(got)?;
        let expected = read(want)?;
        let compare = || {
            if path.extension().is_some_and(|ext| ext == "md") {
                let got = std::str::from_utf8(&actual).map_err(|err| err.to_string())?;
                let want = std::str::from_utf8(&expected).map_err(|err| err.to_string())?;
                compare_markdown(got, want)
            } else if actual == expected {
                Ok(())
            } else {
                Err("non-Markdown file changed".into())
            }
        };
        compare().map_err(|error| format!("{}: {error}", path.display()))?;
    }
    Ok(())
}

fn markdown_data(body: &str) -> impl Iterator<Item = Event<'_>> {
    TextMergeStream::new(Parser::new(body).map(|event| match event {
        Event::SoftBreak => Event::Text(" ".into()),
        other => other,
    }))
}

fn compare_markdown(got: &str, want: &str) -> Result<(), String> {
    let actual = doc::parse(got)?;
    let expected = doc::parse(want)?;
    if actual.frontmatter != expected.frontmatter {
        return Err(format!(
            "frontmatter {:?}, want {:?}",
            actual.frontmatter, expected.frontmatter
        ));
    }
    if markdown_data(&actual.body).ne(markdown_data(&expected.body)) {
        return Err(format!(
            "Markdown data differs\n--- okf-rs\n{got}\n--- okf-core\n{want}"
        ));
    }
    Ok(())
}

fn run_tiers(tiers: &[&str]) {
    let mut cases: Vec<(PathBuf, Value)> = fs::read_dir(corpus().join("recorded"))
        .unwrap()
        .filter_map(|entry| {
            let path = entry.unwrap().path();
            let case: Value =
                serde_json::from_str(&fs::read_to_string(path.join("result.json")).unwrap())
                    .unwrap();
            tiers
                .contains(&case["tier"].as_str().unwrap())
                .then_some((path, case))
        })
        .collect();
    cases.sort_by(|a, b| a.0.cmp(&b.0));
    assert!(!cases.is_empty(), "corpus missing for {tiers:?}");
    let failures: Vec<String> = cases
        .iter()
        .filter_map(|(dir, case)| run_case(dir, case).err())
        .collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases failed:\n\n{}",
        failures.len(),
        cases.len(),
        failures.join("\n\n")
    );
}

#[test]
fn t1_corpus() {
    run_tiers(&["T1"]);
}

#[test]
fn writer_corpus() {
    run_tiers(&["T2", "T3"]);
}

#[test]
fn writer_comparison_ignores_formatting_but_not_data() {
    let oracle = "---\ntitle: Example\ntype: concept\n---\n* [Link](a.md) with text\n";
    let wrapped = "---\ntype: concept\ntitle: 'Example'\n---\n- [Link](a.md) with\n  text\n";
    assert!(compare_markdown(wrapped, oracle).is_ok());
    assert!(compare_markdown(&wrapped.replace("a.md", "b.md"), oracle).is_err());
}
