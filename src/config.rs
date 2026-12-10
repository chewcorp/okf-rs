//! `okf-core.toml` discovery, validation and resolution.
//!
//! Unknown keys and wrong types fail closed with okf-core's (pydantic) error
//! wording, because consumers see that line on stderr with exit code 2.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use toml::{Table, Value};

use crate::paths::{expand_user, resolve};

pub const CONFIG_FILENAME: &str = "okf-core.toml";
pub const SUPPORTED_OKF_VERSION: (u32, u32) = (0, 3);

#[derive(Debug, Default, Clone)]
pub struct Taxonomy {
    pub known_types: Vec<String>,
    pub allowed_types: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct TypeFields {
    pub required_frontmatter: Vec<String>,
    pub optional_frontmatter: Vec<String>,
}

#[derive(Debug, Default, Clone)]
pub struct Profile {
    pub required_frontmatter: Vec<String>,
    pub optional_frontmatter: Vec<String>,
    pub taxonomy: Taxonomy,
    pub type_fields: HashMap<String, TypeFields>,
}

#[derive(Debug, Clone)]
pub struct Source {
    pub url: String,
    pub r#ref: Option<String>,
    pub subpath: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Bundle {
    pub name: String,
    pub bundle_root: PathBuf,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub reserved_filenames: Vec<String>,
    pub listing_fields: Vec<String>,
    pub okf_version: Option<String>,
    pub profile: Option<String>,
    pub directory_metadata_file: String,
    pub okf_cache_dir: Option<PathBuf>,
    pub stable_id_field: Option<String>,
    pub source: Option<Source>,
}

#[derive(Debug, Clone)]
pub struct Config {
    pub config_path: Option<PathBuf>,
    pub project_root: PathBuf,
    pub taxonomy: Taxonomy,
    pub profiles: HashMap<String, Profile>,
    /// In file order.
    pub bundles: Vec<Bundle>,
}

impl Config {
    pub fn bundle(&self, name: &str) -> Option<&Bundle> {
        self.bundles.iter().find(|b| b.name == name)
    }

    pub fn profile_for(&self, bundle: &Bundle) -> Option<&Profile> {
        bundle.profile.as_ref().and_then(|p| self.profiles.get(p))
    }
}

/// Search upward from `start` for `okf-core.toml`.
pub fn discover(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .map(|dir| dir.join(CONFIG_FILENAME))
        .find(|candidate| candidate.is_file())
}

pub fn load(explicit: Option<&str>) -> Result<Config, String> {
    let cwd = resolve(&std::env::current_dir().map_err(|e| e.to_string())?);
    let config_path = match explicit {
        Some(p) => {
            let resolved = resolve(&expand_user(Path::new(p)));
            if !resolved.is_file() {
                return Err(format!(
                    "Config file does not exist: {}",
                    resolved.display()
                ));
            }
            Some(resolved)
        }
        None => discover(&cwd),
    };
    let project_root = match &config_path {
        Some(p) => p.parent().map(resolve).unwrap_or_else(|| cwd.clone()),
        None => cwd,
    };

    let table = match &config_path {
        Some(path) => {
            let text = std::fs::read_to_string(path)
                .map_err(|e| format!("Could not read config file {}: {e}", path.display()))?;
            text.parse::<Table>()
                .map_err(|e| format!("Invalid TOML in {}: {}", path.display(), e.message()))?
        }
        None => Table::new(),
    };

    let mut check = Checker::default();
    let file = check.config_file(&table);
    if !check.errors.is_empty() {
        let where_ = config_path
            .as_ref()
            .map(|p| format!(" in {}", p.display()))
            .unwrap_or_default();
        return Err(format!(
            "Invalid OKF configuration{where_}: {}",
            check.errors.join("; ")
        ));
    }

    let defaults = &file.defaults;
    let default_root = resolve_against(&defaults.bundle_root, &project_root);
    let bundles = if file.bundles.is_empty() {
        vec![Bundle {
            name: "default".into(),
            bundle_root: default_root,
            include: defaults.include.clone(),
            exclude: defaults.exclude.clone(),
            reserved_filenames: defaults.reserved_filenames.clone(),
            listing_fields: defaults.listing_fields.clone(),
            okf_version: defaults.okf_version.clone(),
            profile: None,
            directory_metadata_file: defaults.directory_metadata_file.clone(),
            okf_cache_dir: None,
            stable_id_field: None,
            source: None,
        }]
    } else {
        file.bundles
            .into_iter()
            .map(|(name, raw)| {
                let root = resolve_against(
                    raw.bundle_root.as_deref().unwrap_or(&defaults.bundle_root),
                    &project_root,
                );
                Bundle {
                    name,
                    include: raw.include.unwrap_or_else(|| defaults.include.clone()),
                    exclude: raw.exclude.unwrap_or_else(|| defaults.exclude.clone()),
                    reserved_filenames: raw
                        .reserved_filenames
                        .unwrap_or_else(|| defaults.reserved_filenames.clone()),
                    listing_fields: raw
                        .listing_fields
                        .unwrap_or_else(|| defaults.listing_fields.clone()),
                    okf_version: raw.okf_version.or_else(|| defaults.okf_version.clone()),
                    profile: raw.profile,
                    directory_metadata_file: raw
                        .directory_metadata_file
                        .unwrap_or_else(|| defaults.directory_metadata_file.clone()),
                    okf_cache_dir: raw.okf_cache_dir.map(|d| resolve_against(&d, &root)),
                    stable_id_field: raw.stable_id_field,
                    source: raw.source,
                    bundle_root: root,
                }
            })
            .collect()
    };

    for bundle in &bundles {
        if let Some(profile) = &bundle.profile
            && !file.profiles.contains_key(profile)
        {
            return Err(format!(
                "Invalid OKF configuration: config: Value error, bundle '{}' references profile '{}' which does not exist",
                bundle.name, profile
            ));
        }
    }

    Ok(Config {
        config_path,
        project_root,
        taxonomy: file.taxonomy,
        profiles: file.profiles,
        bundles,
    })
}

fn resolve_against(path: &str, base: &Path) -> PathBuf {
    let expanded = expand_user(Path::new(path));
    if expanded.is_absolute() {
        resolve(&expanded)
    } else {
        resolve(&base.join(expanded))
    }
}

pub fn parse_okf_version(version: &str) -> Result<(u32, u32), String> {
    let bad = || format!("OKF version must use '<major>.<minor>' form, got '{version}'");
    let (major, minor) = version.split_once('.').ok_or_else(bad)?;
    let part = |s: &str| -> Option<u32> {
        let ok = !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_digit())
            && (s == "0" || !s.starts_with('0'));
        if ok { s.parse().ok() } else { None }
    };
    match (part(major), part(minor)) {
        (Some(a), Some(b)) => Ok((a, b)),
        _ => Err(bad()),
    }
}

fn validate_okf_version(version: &str) -> Result<(), String> {
    let parsed = parse_okf_version(version)?;
    if parsed > SUPPORTED_OKF_VERSION {
        let (a, b) = SUPPORTED_OKF_VERSION;
        return Err(format!(
            "OKF version '{version}' is newer than supported version '{a}.{b}'"
        ));
    }
    Ok(())
}

struct Defaults {
    bundle_root: String,
    include: Vec<String>,
    exclude: Vec<String>,
    reserved_filenames: Vec<String>,
    listing_fields: Vec<String>,
    directory_metadata_file: String,
    okf_version: Option<String>,
}

#[derive(Default)]
struct RawBundle {
    bundle_root: Option<String>,
    include: Option<Vec<String>>,
    exclude: Option<Vec<String>>,
    reserved_filenames: Option<Vec<String>>,
    listing_fields: Option<Vec<String>>,
    okf_version: Option<String>,
    profile: Option<String>,
    directory_metadata_file: Option<String>,
    okf_cache_dir: Option<String>,
    stable_id_field: Option<String>,
    source: Option<Source>,
}

struct ConfigFile {
    defaults: Defaults,
    taxonomy: Taxonomy,
    profiles: HashMap<String, Profile>,
    bundles: Vec<(String, RawBundle)>,
}

/// Collects pydantic-style `loc: message` errors while reading the TOML.
#[derive(Default)]
struct Checker {
    errors: Vec<String>,
}

const PATH_ERROR: &str = "Input is not a valid path for <class 'pathlib._local.Path'>";

impl Checker {
    fn err(&mut self, loc: &str, msg: impl AsRef<str>) {
        self.errors.push(format!("{loc}: {}", msg.as_ref()));
    }

    fn extras(&mut self, table: &Table, allowed: &[&str], loc: &str) {
        for key in table.keys() {
            if !allowed.contains(&key.as_str()) {
                self.err(&join(loc, key), "Extra inputs are not permitted");
            }
        }
    }

    fn table<'a>(&mut self, value: &'a Value, loc: &str) -> Option<&'a Table> {
        let t = value.as_table();
        if t.is_none() {
            self.err(loc, "Input should be a valid dictionary");
        }
        t
    }

    fn string(&mut self, t: &Table, key: &str, loc: &str) -> Option<String> {
        let v = t.get(key)?;
        let loc = join(loc, key);
        match v.as_str() {
            Some(s) => Some(s.to_string()),
            None => {
                self.err(&loc, "Input should be a valid string");
                None
            }
        }
    }

    fn path(&mut self, t: &Table, key: &str, loc: &str) -> Option<String> {
        let v = t.get(key)?;
        match v.as_str() {
            Some(s) => Some(s.to_string()),
            None => {
                self.err(&join(loc, key), PATH_ERROR);
                None
            }
        }
    }

    fn list(&mut self, t: &Table, key: &str, loc: &str) -> Option<Vec<String>> {
        let v = t.get(key)?;
        let loc = join(loc, key);
        let Some(items) = v.as_array() else {
            self.err(&loc, "Input should be a valid tuple");
            return None;
        };
        let mut out = Vec::new();
        let mut ok = true;
        for (i, item) in items.iter().enumerate() {
            match item.as_str() {
                Some(s) => out.push(s.to_string()),
                None => {
                    self.err(
                        &join(&loc, &i.to_string()),
                        "Input should be a valid string",
                    );
                    ok = false;
                }
            }
        }
        ok.then_some(out)
    }

    fn okf_version(&mut self, t: &Table, loc: &str) -> Option<String> {
        let v = self.string(t, "okf_version", loc)?;
        if let Err(e) = validate_okf_version(&v) {
            self.err(&join(loc, "okf_version"), format!("Value error, {e}"));
            return None;
        }
        Some(v)
    }

    fn metadata_file(&mut self, t: &Table, loc: &str) -> Option<String> {
        let v = self.string(t, "directory_metadata_file", loc)?;
        if v.contains('/') || v.contains('\\') || v.is_empty() || v == "." || v == ".." {
            self.err(
                &join(loc, "directory_metadata_file"),
                format!("Value error, directory_metadata_file '{v}' must be a simple filename, not a path"),
            );
            return None;
        }
        Some(v)
    }

    fn config_file(&mut self, root: &Table) -> ConfigFile {
        self.extras(root, &["defaults", "taxonomy", "profiles", "bundles"], "");
        let defaults = self.defaults(root.get("defaults"));
        let taxonomy = match root.get("taxonomy") {
            Some(v) => self.taxonomy(v, "taxonomy"),
            None => Taxonomy::default(),
        };
        let mut profiles = HashMap::new();
        if let Some(v) = root.get("profiles")
            && let Some(t) = self.table(v, "profiles")
        {
            for (name, pv) in t {
                profiles.insert(name.clone(), self.profile(pv, &join("profiles", name)));
            }
        }
        let mut bundles = Vec::new();
        if let Some(v) = root.get("bundles")
            && let Some(t) = self.table(v, "bundles")
        {
            for (name, bv) in t {
                bundles.push((name.clone(), self.bundle(bv, &join("bundles", name))));
            }
        }
        ConfigFile {
            defaults,
            taxonomy,
            profiles,
            bundles,
        }
    }

    fn defaults(&mut self, value: Option<&Value>) -> Defaults {
        let mut d = Defaults {
            bundle_root: ".".into(),
            include: vec!["**/*.md".into()],
            exclude: vec![],
            reserved_filenames: vec!["index.md".into(), "log.md".into()],
            listing_fields: vec![],
            directory_metadata_file: "_directory.yml".into(),
            okf_version: None,
        };
        let Some(t) = value.and_then(|v| self.table(v, "defaults")) else {
            return d;
        };
        let loc = "defaults";
        if let Some(v) = self.path(t, "bundle_root", loc) {
            d.bundle_root = v;
        }
        if let Some(v) = self.list(t, "include", loc) {
            d.include = v;
        }
        if let Some(v) = self.list(t, "exclude", loc) {
            d.exclude = v;
        }
        if let Some(v) = self.list(t, "reserved_filenames", loc) {
            d.reserved_filenames = v;
        }
        self.concept_path_strategy(t, loc);
        if let Some(v) = self.list(t, "listing_fields", loc) {
            d.listing_fields = v;
        }
        if let Some(v) = self.metadata_file(t, loc) {
            d.directory_metadata_file = v;
        }
        d.okf_version = self.okf_version(t, loc);
        self.extras(
            t,
            &[
                "bundle_root",
                "include",
                "exclude",
                "reserved_filenames",
                "concept_path_strategy",
                "listing_fields",
                "directory_metadata_file",
                "okf_version",
            ],
            loc,
        );
        d
    }

    // Only "relative-path" exists; okf-core accepts any string here.
    fn concept_path_strategy(&mut self, t: &Table, loc: &str) {
        self.string(t, "concept_path_strategy", loc);
    }

    fn taxonomy(&mut self, value: &Value, loc: &str) -> Taxonomy {
        let Some(t) = self.table(value, loc) else {
            return Taxonomy::default();
        };
        let tax = Taxonomy {
            known_types: self.list(t, "known_types", loc).unwrap_or_default(),
            allowed_types: self.list(t, "allowed_types", loc).unwrap_or_default(),
        };
        self.extras(t, &["known_types", "allowed_types"], loc);
        tax
    }

    fn profile(&mut self, value: &Value, loc: &str) -> Profile {
        let Some(t) = self.table(value, loc) else {
            return Profile::default();
        };
        let mut p = Profile {
            required_frontmatter: self
                .list(t, "required_frontmatter", loc)
                .unwrap_or_default(),
            optional_frontmatter: self
                .list(t, "optional_frontmatter", loc)
                .unwrap_or_default(),
            ..Profile::default()
        };
        if let Some(v) = t.get("taxonomy") {
            p.taxonomy = self.taxonomy(v, &join(loc, "taxonomy"));
        }
        if let Some(v) = t.get("type_fields") {
            let tf_loc = join(loc, "type_fields");
            if let Some(tt) = self.table(v, &tf_loc) {
                for (ty, fv) in tt {
                    let floc = join(&tf_loc, ty);
                    if let Some(ft) = self.table(fv, &floc) {
                        let fields = TypeFields {
                            required_frontmatter: self
                                .list(ft, "required_frontmatter", &floc)
                                .unwrap_or_default(),
                            optional_frontmatter: self
                                .list(ft, "optional_frontmatter", &floc)
                                .unwrap_or_default(),
                        };
                        self.extras(ft, &["required_frontmatter", "optional_frontmatter"], &floc);
                        p.type_fields.insert(ty.clone(), fields);
                    }
                }
            }
        }
        self.extras(
            t,
            &[
                "required_frontmatter",
                "optional_frontmatter",
                "taxonomy",
                "type_fields",
            ],
            loc,
        );
        p
    }

    fn bundle(&mut self, value: &Value, loc: &str) -> RawBundle {
        let Some(t) = self.table(value, loc) else {
            return RawBundle::default();
        };
        let mut b = RawBundle {
            bundle_root: self.path(t, "bundle_root", loc),
            include: self.list(t, "include", loc),
            exclude: self.list(t, "exclude", loc),
            reserved_filenames: self.list(t, "reserved_filenames", loc),
            ..RawBundle::default()
        };
        self.concept_path_strategy(t, loc);
        b.listing_fields = self.list(t, "listing_fields", loc);
        b.okf_version = self.okf_version(t, loc);
        b.profile = self.string(t, "profile", loc);
        b.directory_metadata_file = self.metadata_file(t, loc);
        b.okf_cache_dir = self.path(t, "okf_cache_dir", loc);
        b.stable_id_field = self.string(t, "stable_id_field", loc).and_then(|s| {
            let s = s.trim().to_string();
            if s.is_empty() {
                self.err(
                    &join(loc, "stable_id_field"),
                    "Value error, stable_id_field must not be empty or whitespace",
                );
                None
            } else {
                Some(s)
            }
        });
        if let Some(v) = t.get("source") {
            b.source = self.source(v, &join(loc, "source"));
        }
        self.extras(
            t,
            &[
                "bundle_root",
                "include",
                "exclude",
                "reserved_filenames",
                "concept_path_strategy",
                "listing_fields",
                "okf_version",
                "profile",
                "directory_metadata_file",
                "okf_cache_dir",
                "stable_id_field",
                "source",
            ],
            loc,
        );
        b
    }

    fn source(&mut self, value: &Value, loc: &str) -> Option<Source> {
        let t = self.table(value, loc)?;
        let non_blank = |this: &mut Self, key: &str| -> Option<String> {
            let v = this.string(t, key, loc)?;
            let s = v.trim().to_string();
            if s.is_empty() {
                this.err(
                    &join(loc, key),
                    format!("Value error, {key} must not be empty or whitespace"),
                );
                return None;
            }
            Some(s)
        };
        let url = non_blank(self, "url");
        if !t.contains_key("url") {
            self.err(&join(loc, "url"), "Field required");
        }
        let r#ref = non_blank(self, "ref");
        let subpath = non_blank(self, "subpath");
        self.extras(t, &["url", "ref", "subpath"], loc);
        Some(Source {
            url: url?,
            r#ref,
            subpath,
        })
    }
}

fn join(loc: &str, key: &str) -> String {
    if loc.is_empty() {
        key.to_string()
    } else {
        format!("{loc}.{key}")
    }
}
