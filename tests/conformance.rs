//! Runs the vendored okf-conformance corpus (see tests/conformance/README.md)
//! against this crate's `okf` binary.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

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

fn run_case(dir: &Path) -> Result<(), String> {
    let case: Value =
        serde_json::from_str(&fs::read_to_string(dir.join("result.json")).unwrap()).unwrap();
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
    let _ = fs::remove_dir_all(&tmp);

    let code = out.status.code().unwrap_or(-1) as i64;
    if code != case["exit_code"].as_i64().unwrap() {
        return Err(format!(
            "{id}: exit {code}, want {}\nstderr: {}",
            case["exit_code"],
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stderr = tokenize(&String::from_utf8_lossy(&out.stderr), &root);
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
            json_eq(&tokenize_json(got, &root), &want, "", id)
        }
        Err(_) if tokenize(&stdout, &root) == want_out => Ok(()),
        Err(_) => Err(format!(
            "{id}: stdout\n got: {stdout:?}\nwant: {want_out:?}"
        )),
    }
}

#[test]
fn t1_corpus() {
    let mut dirs: Vec<PathBuf> = fs::read_dir(corpus().join("recorded"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    dirs.sort();
    assert!(!dirs.is_empty(), "corpus missing");
    let failures: Vec<String> = dirs.iter().filter_map(|d| run_case(d).err()).collect();
    assert!(
        failures.is_empty(),
        "{} of {} cases failed:\n\n{}",
        failures.len(),
        dirs.len(),
        failures.join("\n\n")
    );
}
