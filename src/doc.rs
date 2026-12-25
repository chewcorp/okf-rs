//! Concept documents: YAML frontmatter split and parse.

use serde_json::{Map, Number, Value};
use yaml_rust2::{Yaml, YamlLoader};

pub type Frontmatter = Map<String, Value>;

pub struct Document {
    pub frontmatter: Frontmatter,
    pub body: String,
}

/// Split `---` frontmatter from the body. `None` when there is no opening
/// delimiter; `Err` when it is never closed.
pub fn split_frontmatter(markdown: &str) -> Result<(Option<&str>, &str), String> {
    let mut lines = markdown.split_inclusive('\n');
    let Some(first) = lines.next() else {
        return Ok((None, markdown));
    };
    if first.trim_end_matches(['\r', '\n']) != "---" {
        return Ok((None, markdown));
    }
    let mut offset = first.len();
    for line in lines {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            let yaml = &markdown[first.len()..offset];
            return Ok((Some(yaml), &markdown[offset + line.len()..]));
        }
        offset += line.len();
    }
    Err("Unterminated YAML frontmatter".into())
}

pub fn parse(markdown: &str) -> Result<Document, String> {
    let (yaml, body) = split_frontmatter(markdown)?;
    let frontmatter = match yaml {
        Some(src) => parse_frontmatter(src)?,
        None => Map::new(),
    };
    Ok(Document {
        frontmatter,
        body: body.to_string(),
    })
}

pub fn parse_frontmatter(src: &str) -> Result<Frontmatter, String> {
    let docs =
        YamlLoader::load_from_str(src).map_err(|e| format!("Invalid YAML frontmatter: {e}"))?;
    match docs.into_iter().next() {
        None | Some(Yaml::Null) => Ok(Map::new()),
        Some(Yaml::Hash(hash)) => {
            let mut out = Map::new();
            for (k, v) in hash {
                let Yaml::String(key) = k else {
                    return Err("YAML frontmatter keys must be strings".into());
                };
                out.insert(key, to_json(v)?);
            }
            Ok(out)
        }
        Some(_) => Err("YAML frontmatter must be a mapping".into()),
    }
}

/// Parse a standalone YAML file (directory metadata) into a mapping.
pub fn parse_yaml_mapping(src: &str) -> Result<Option<Frontmatter>, String> {
    match YamlLoader::load_from_str(src)
        .map_err(|e| e.to_string())?
        .into_iter()
        .next()
    {
        None | Some(Yaml::Null) => Ok(Some(Map::new())),
        Some(Yaml::Hash(_)) => parse_frontmatter(src).map(Some),
        Some(_) => Ok(None),
    }
}

fn to_json(y: Yaml) -> Result<Value, String> {
    Ok(match y {
        Yaml::Null | Yaml::BadValue => Value::Null,
        Yaml::Boolean(b) => Value::Bool(b),
        Yaml::Integer(i) => Value::Number(i.into()),
        Yaml::Real(s) => match s.parse::<f64>().ok().and_then(Number::from_f64) {
            Some(n) => Value::Number(n),
            None => Value::String(s),
        },
        Yaml::String(s) => Value::String(s),
        Yaml::Array(items) => {
            Value::Array(items.into_iter().map(to_json).collect::<Result<_, _>>()?)
        }
        Yaml::Hash(hash) => {
            let mut out = Map::new();
            for (k, v) in hash {
                out.insert(key_string(k), to_json(v)?);
            }
            Value::Object(out)
        }
        Yaml::Alias(_) => return Err("Invalid YAML frontmatter: unresolved alias".into()),
        #[allow(unreachable_patterns)]
        _ => Value::Null,
    })
}

fn key_string(k: Yaml) -> String {
    match k {
        Yaml::String(s) | Yaml::Real(s) => s,
        Yaml::Integer(i) => i.to_string(),
        Yaml::Boolean(b) => {
            if b {
                "true".into()
            } else {
                "false".into()
            }
        }
        _ => "null".into(),
    }
}

/// A scalar frontmatter value as text, spelled as Python's `str()` does.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Null => "None".into(),
        Value::Number(n) => py_number(n),
        other => py_repr(other),
    }
}

fn py_number(n: &Number) -> String {
    match n.as_f64() {
        Some(f) if n.is_f64() && f.fract() == 0.0 && f.abs() < 1e16 => format!("{f:.1}"),
        _ => n.to_string(),
    }
}

/// A value quoted for messages, spelled as Python's `repr()` does.
pub fn py_repr(v: &Value) -> String {
    match v {
        Value::String(s) => repr_str(s),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(py_repr).collect::<Vec<_>>().join(", ")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}: {}", repr_str(k), py_repr(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => py_str(other),
    }
}

pub fn repr_str(s: &str) -> String {
    if s.contains('\'') && !s.contains('"') {
        format!("\"{s}\"")
    } else {
        format!("'{}'", s.replace('\\', "\\\\").replace('\'', "\\'"))
    }
}

/// Collapse CR/LF runs to one space and trim.
pub fn normalize_inline(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_break = false;
    for c in s.chars() {
        if c == '\r' || c == '\n' {
            if !in_break {
                out.push(' ');
            }
            in_break = true;
        } else {
            out.push(c);
            in_break = false;
        }
    }
    out.trim().to_string()
}

/// A frontmatter string field as one line, or `None` when absent or blank.
pub fn inline_field(fm: &Frontmatter, key: &str) -> Option<String> {
    let v = fm.get(key)?;
    if v.is_null() {
        return None;
    }
    let s = normalize_inline(&py_str(v));
    (!s.is_empty()).then_some(s)
}

/// The `type` field when it is a non-blank string.
pub fn concept_type(fm: &Frontmatter) -> Option<&str> {
    fm.get("type")?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_and_parses() {
        let d = parse("---\ntype: concept\ntitle: A\n---\n\nBody\n").unwrap();
        assert_eq!(d.frontmatter["type"], "concept");
        assert_eq!(d.body, "\nBody\n");
        assert!(parse("---\ntype: x\n").is_err());
        assert!(parse("no frontmatter\n").unwrap().frontmatter.is_empty());
    }

    #[test]
    fn rejects_bad_frontmatter() {
        assert!(parse("---\n- a\n---\n").is_err());
        assert!(parse("---\na: 1\na: 2\n---\n").is_err());
    }

    #[test]
    fn yaml_core_schema_scalars() {
        let d = parse("---\na: yes\nb: true\nc: 010\nd: 1.5\ne: ~\n---\n").unwrap();
        assert_eq!(d.frontmatter["a"], "yes");
        assert_eq!(d.frontmatter["b"], true);
        assert_eq!(d.frontmatter["c"], 10);
        assert_eq!(d.frontmatter["d"], 1.5);
        assert!(d.frontmatter["e"].is_null());
    }
}
