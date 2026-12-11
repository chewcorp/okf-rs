//! `graph-report`: per-bundle `GRAPH_REPORT.md` and `graph.json`, plus a
//! `SUMMARY.md` rollup. Diagnostics only: never touches a bundle.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

use crate::config::{Bundle, Config};
use crate::graph;
use crate::listing;
use crate::md::escape_inline;
use crate::paths::{rel_posix, resolve};

const EDGE_POLICY: &str = "directed unique-edge; self-links + unlisted-endpoint off unique edges; fragments not recovered; WCC/AP on undirected unique-edge projection";
const TOP_N: usize = 10;

pub struct Node {
    id: String,
    path: String,
    r#type: String,
    title: Option<String>,
    description: Option<String>,
    inbound: u64,
    outbound: u64,
    pagerank: f64,
    unique_in: u64,
    unique_out: u64,
}

impl Node {
    fn is_orphan(&self) -> bool {
        self.inbound == 0 && self.outbound == 0
    }
}

/// The normalized unique-edge view of one bundle (okf-core's `graph.json`
/// `normalized_graph`).
pub struct Model {
    name: String,
    nodes: Vec<Node>,
    /// `(source, target) -> link texts`, distinct listed endpoints only.
    edges: BTreeMap<(String, String), Vec<String>>,
    self_links: BTreeMap<String, Vec<String>>,
    excluded: Vec<Value>,
    broken: Vec<Value>,
    problems: Vec<Value>,
}

fn portable_target(path: &Path, root: &Path) -> String {
    let resolved = resolve(path);
    if let Some(rel) = rel_posix(&resolved, root) {
        return rel;
    }
    let t: Vec<_> = resolved.components().collect();
    let r: Vec<_> = root.components().collect();
    let common = t.iter().zip(&r).take_while(|(a, b)| a == b).count();
    let mut parts = vec!["..".to_string(); r.len() - common];
    parts.extend(
        t[common..]
            .iter()
            .map(|c| c.as_os_str().to_string_lossy().into_owned()),
    );
    parts.join("/")
}

pub fn model(bundle: &Bundle) -> Model {
    let root = &bundle.bundle_root;
    let g = graph::build(bundle);
    let listing = listing::list(bundle, &g.manifest);
    let rel = |p: &Path| rel_posix(&resolve(p), root).unwrap_or_else(|| p.display().to_string());

    let mut outbound: HashMap<&str, u64> = HashMap::new();
    let mut inbound: HashMap<&str, u64> = HashMap::new();
    for l in &g.links {
        *outbound.entry(&l.source_concept_id).or_default() += 1;
        if let Some(t) = &l.target_concept_id {
            *inbound.entry(t).or_default() += 1;
        }
    }
    let all: BTreeSet<String> = g
        .manifest
        .concepts
        .iter()
        .map(|e| e.concept_id.clone())
        .collect();
    let pairs: Vec<(String, String)> = g
        .links
        .iter()
        .filter_map(|l| Some((l.source_concept_id.clone(), l.target_concept_id.clone()?)))
        .collect();
    let ranks = graph::pagerank(&all, &pairs);

    let listed: HashSet<&str> = listing
        .concepts
        .iter()
        .map(|c| c.entry.concept_id.as_str())
        .collect();
    let mut edges: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    let mut self_links: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut excluded = Vec::new();
    for l in &g.links {
        let s = &l.source_concept_id;
        match &l.target_concept_id {
            Some(t) if listed.contains(s.as_str()) && listed.contains(t.as_str()) => {
                let texts = if s == t {
                    self_links.entry(s.clone()).or_default()
                } else {
                    edges.entry((s.clone(), t.clone())).or_default()
                };
                texts.push(l.text.clone());
            }
            t => excluded.push(json!({
                "source_id": s, "target_id": t, "text": l.text, "reason": "unlisted-endpoint",
                "source_path": rel(&l.source_path), "target_path": portable_target(&l.target_path, root),
            })),
        }
    }
    excluded.sort_by_key(|v| {
        (
            v["source_id"].to_string(),
            v["target_id"].to_string(),
            v["text"].to_string(),
        )
    });

    let mut unique_in: HashMap<&str, u64> = HashMap::new();
    let mut unique_out: HashMap<&str, u64> = HashMap::new();
    for (s, t) in edges.keys() {
        *unique_out.entry(s).or_default() += 1;
        *unique_in.entry(t).or_default() += 1;
    }
    let mut nodes: Vec<Node> = listing
        .concepts
        .iter()
        .map(|c| {
            let id = c.entry.concept_id.as_str();
            Node {
                id: id.to_string(),
                path: rel(&c.entry.path),
                r#type: c.r#type.clone(),
                title: c.title.clone(),
                description: c.description.clone(),
                inbound: inbound.get(id).copied().unwrap_or(0),
                outbound: outbound.get(id).copied().unwrap_or(0),
                pagerank: ranks.get(id).copied().unwrap_or(0.0),
                unique_in: unique_in.get(id).copied().unwrap_or(0),
                unique_out: unique_out.get(id).copied().unwrap_or(0),
            }
        })
        .collect();
    nodes.sort_by(|a, b| a.id.cmp(&b.id));

    let mut broken: Vec<Value> = g
        .broken_links
        .iter()
        .map(|l| {
            json!({
                "source_id": l.source_concept_id, "source_path": rel(&l.source_path), "text": l.text,
                "target": l.target, "target_path": portable_target(&l.target_path, root),
                "target_concept_id": l.target_concept_id, "title": l.title,
            })
        })
        .collect();
    broken.sort_by_key(|v| {
        (
            v["source_id"].to_string(),
            v["target"].to_string(),
            v["text"].to_string(),
        )
    });

    let mut seen = HashSet::new();
    let mut problems: Vec<Value> = g
        .problems_json()
        .into_iter()
        .chain(listing.problems)
        .map(|mut p| {
            let path = p["path"]
                .as_str()
                .map(|s| rel(Path::new(s)))
                .unwrap_or_default();
            p["path"] = Value::String(path);
            p
        })
        .filter(|p| seen.insert(p.to_string()))
        .collect();
    let key = |p: &Value| {
        ["path", "kind", "concept_id", "message"].map(|k| p[k].as_str().unwrap_or("").to_string())
    };
    problems.sort_by_key(key);

    Model {
        name: bundle.name.clone(),
        nodes,
        edges,
        self_links,
        excluded,
        broken,
        problems,
    }
}

pub struct Analysis {
    link_instances: usize,
    density: f64,
    reciprocal: f64,
    mean_in: f64,
    median_in: f64,
    mean_out: f64,
    median_out: f64,
    /// Weakly connected components, largest first.
    components: Vec<Vec<String>>,
    /// Cut vertices with the regions left after removing each.
    articulation: Vec<(String, Vec<Vec<String>>)>,
    top_pagerank: Vec<(String, f64)>,
    top_inbound: Vec<(String, f64)>,
    orphans: Vec<String>,
    zero_in: Vec<String>,
    zero_out: Vec<String>,
}

fn mean_median(mut v: Vec<u64>) -> (f64, f64) {
    if v.is_empty() {
        return (0.0, 0.0);
    }
    v.sort_unstable();
    let n = v.len();
    let mean = v.iter().sum::<u64>() as f64 / n as f64;
    let median = if n % 2 == 1 {
        v[n / 2] as f64
    } else {
        (v[n / 2 - 1] + v[n / 2]) as f64 / 2.0
    };
    (mean, median)
}

/// Sort groups `(-len, first member)`, each group already sorted.
fn sort_groups(groups: &mut [Vec<String>]) {
    groups.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a[0].cmp(&b[0])));
}

/// Pieces of `members` reachable from each other without passing `removed`.
fn regions(
    members: &[String],
    removed: Option<&str>,
    adj: &BTreeMap<&str, BTreeSet<&str>>,
) -> Vec<Vec<String>> {
    let mut seen: HashSet<&str> = removed.into_iter().collect();
    let mut out = Vec::new();
    for start in members {
        if !seen.insert(start) {
            continue;
        }
        let mut piece = vec![start.clone()];
        let mut stack = vec![start.as_str()];
        while let Some(n) = stack.pop() {
            for &m in &adj[n] {
                if seen.insert(m) {
                    piece.push(m.to_string());
                    stack.push(m);
                }
            }
        }
        piece.sort();
        out.push(piece);
    }
    sort_groups(&mut out);
    out
}

fn cut_vertices(adj: &BTreeMap<&str, BTreeSet<&str>>) -> BTreeSet<String> {
    // Iterative Hopcroft-Tarjan, roots visited in id order.
    let mut disc: HashMap<&str, usize> = HashMap::new();
    let mut low: HashMap<&str, usize> = HashMap::new();
    let mut out = BTreeSet::new();
    let mut clock = 0;
    for &root in adj.keys() {
        if disc.contains_key(root) {
            continue;
        }
        clock += 1;
        disc.insert(root, clock);
        low.insert(root, clock);
        let mut root_children = 0;
        let mut stack: Vec<(&str, Option<&str>, Vec<&str>)> =
            vec![(root, None, adj[root].iter().rev().copied().collect())];
        while let Some((node, parent, pending)) = stack.last_mut() {
            let (node, parent) = (*node, *parent);
            if let Some(next) = pending.pop() {
                if let Some(&d) = disc.get(next) {
                    if Some(next) != parent {
                        let l = low[node].min(d);
                        low.insert(node, l);
                    }
                } else {
                    clock += 1;
                    disc.insert(next, clock);
                    low.insert(next, clock);
                    if parent.is_none() {
                        root_children += 1;
                    }
                    stack.push((next, Some(node), adj[next].iter().rev().copied().collect()));
                }
                continue;
            }
            stack.pop();
            if let Some(p) = parent {
                let l = low[p].min(low[node]);
                low.insert(p, l);
                if stack.len() > 1 && low[node] >= disc[p] {
                    out.insert(p.to_string());
                }
            }
        }
        if root_children >= 2 {
            out.insert(root.to_string());
        }
    }
    out
}

fn top(nodes: &[Node], value: impl Fn(&Node) -> f64) -> Vec<(String, f64)> {
    let mut ranked: Vec<(String, f64)> = nodes.iter().map(|n| (n.id.clone(), value(n))).collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ranked.truncate(TOP_N);
    ranked
}

pub fn analyze(m: &Model) -> Analysis {
    let n = m.nodes.len();
    let e = m.edges.len();
    let mut adj: BTreeMap<&str, BTreeSet<&str>> = m
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), BTreeSet::new()))
        .collect();
    for (s, t) in m.edges.keys() {
        adj.get_mut(s.as_str()).unwrap().insert(t);
        adj.get_mut(t.as_str()).unwrap().insert(s);
    }
    let ids: Vec<String> = m.nodes.iter().map(|n| n.id.clone()).collect();
    let components = regions(&ids, None, &adj);
    let component_of: HashMap<&str, &Vec<String>> = components
        .iter()
        .flat_map(|c| c.iter().map(move |id| (id.as_str(), c)))
        .collect();
    let articulation = cut_vertices(&adj)
        .into_iter()
        .map(|id| {
            let r = regions(component_of[id.as_str()], Some(&id), &adj);
            (id, r)
        })
        .collect();
    let reciprocal = m
        .edges
        .keys()
        .filter(|(s, t)| m.edges.contains_key(&(t.clone(), s.clone())))
        .count();
    let (mean_in, median_in) = mean_median(m.nodes.iter().map(|n| n.unique_in).collect());
    let (mean_out, median_out) = mean_median(m.nodes.iter().map(|n| n.unique_out).collect());
    let pick = |f: &dyn Fn(&Node) -> bool| {
        m.nodes
            .iter()
            .filter(|n| f(n))
            .map(|n| n.id.clone())
            .collect()
    };
    Analysis {
        link_instances: m.edges.values().map(Vec::len).sum(),
        density: if n >= 2 {
            e as f64 / (n * (n - 1)) as f64
        } else {
            0.0
        },
        reciprocal: if e > 0 {
            reciprocal as f64 / e as f64
        } else {
            0.0
        },
        mean_in,
        median_in,
        mean_out,
        median_out,
        components,
        articulation,
        top_pagerank: top(&m.nodes, |n| n.pagerank),
        top_inbound: top(&m.nodes, |n| n.inbound as f64),
        orphans: pick(&|n| n.is_orphan()),
        zero_in: pick(&|n| n.inbound == 0),
        zero_out: pick(&|n| n.outbound == 0),
    }
}

/// `graph.json`: the same schema okf-core writes (keys sorted).
pub fn graph_json(m: &Model, a: &Analysis) -> Value {
    let texts = |v: &Vec<String>| json!({"instance_count": v.len(), "texts": v});
    let ranked = |v: &Vec<(String, f64)>| -> Vec<Value> {
        v.iter()
            .map(|(id, value)| json!({"concept_id": id, "value": value}))
            .collect()
    };
    let doc = json!({
        "schema_version": 1,
        "normalized_graph": {
            "bundle_name": m.name,
            "nodes": m.nodes.iter().map(|n| json!({
                "concept_id": n.id, "path": n.path, "type": n.r#type, "title": n.title,
                "description": n.description, "inbound_link_count": n.inbound,
                "outbound_link_count": n.outbound, "pagerank": n.pagerank, "is_orphan": n.is_orphan(),
                "unique_inbound_degree": n.unique_in, "unique_outbound_degree": n.unique_out,
            })).collect::<Vec<_>>(),
            "edges": m.edges.iter().map(|((s, t), v)| {
                let mut e = texts(v);
                e["source_id"] = json!(s);
                e["target_id"] = json!(t);
                e
            }).collect::<Vec<_>>(),
            "self_links": m.self_links.iter().map(|(id, v)| {
                let mut e = texts(v);
                e["concept_id"] = json!(id);
                e
            }).collect::<Vec<_>>(),
            "broken_links": m.broken,
            "excluded_links": m.excluded,
            "problems": m.problems,
        },
        "analysis": {
            "bundle_name": m.name,
            "overview": {
                "concept_count": m.nodes.len(),
                "link_instance_count": a.link_instances,
                "unique_directed_edge_count": m.edges.len(),
                "density": a.density,
                "reciprocal_edge_ratio": a.reciprocal,
                "mean_in_degree": a.mean_in,
                "median_in_degree": a.median_in,
                "mean_out_degree": a.mean_out,
                "median_out_degree": a.median_out,
            },
            "components": {
                "count": a.components.len(),
                "sizes": a.components.iter().map(Vec::len).collect::<Vec<_>>(),
                "other_memberships": a.components.get(1..).unwrap_or_default(),
            },
            "articulation_points": a.articulation.iter()
                .map(|(id, r)| json!({"concept_id": id, "regions": r})).collect::<Vec<_>>(),
            "top_by_pagerank": ranked(&a.top_pagerank),
            "top_by_inbound": ranked(&a.top_inbound),
            "diagnostics": {"orphans": a.orphans, "zero_inbound": a.zero_in, "zero_outbound": a.zero_out},
        },
    });
    sorted(doc)
}

fn sorted(v: Value) -> Value {
    match v {
        Value::Object(map) => {
            let mut entries: Vec<(String, Value)> = map.into_iter().collect();
            entries.sort_by(|a, b| a.0.cmp(&b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k, sorted(v)))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(items) => Value::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn f6(v: f64) -> String {
    format!("{v:.6}")
}

fn section(heading: &str, items: Vec<String>) -> String {
    let body = if items.is_empty() {
        "None.".to_string()
    } else {
        items.join("\n")
    };
    format!("### {heading}\n\n{body}")
}

pub struct Provenance {
    pub generated_at: String,
    pub version: String,
}

pub fn render_report(m: &Model, a: &Analysis, p: &Provenance) -> String {
    let titles: HashMap<&str, &Option<String>> =
        m.nodes.iter().map(|n| (n.id.as_str(), &n.title)).collect();
    let label = |id: &str| match titles.get(id).and_then(|t| t.as_ref()) {
        Some(t) if t != id => format!("{} ({})", escape_inline(t), escape_inline(id)),
        _ => escape_inline(id),
    };
    let labels = |ids: &[String]| {
        ids.iter()
            .map(|id| format!("- {}", label(id)))
            .collect::<Vec<_>>()
    };
    let name = &m.name;
    let mut out = vec!["# Graph report".to_string()];

    out.push(format!(
        "## Provenance\n\n- Bundle: {}\n- OKF version: {}\n- Generated at: {}\n- Edge-interpretation policy: {}\n\n### Source commands\n\n```sh\nokf graph --bundle {name}\nokf list-concepts --bundle {name} --with-graph-counts\n```",
        escape_inline(name),
        escape_inline(&p.version),
        escape_inline(&p.generated_at),
        escape_inline(EDGE_POLICY),
    ));

    let sizes: Vec<String> = a.components.iter().map(|c| c.len().to_string()).collect();
    out.push(format!(
        "## Graph overview\n\n- Concepts: {}\n- Link instances: {}\n- Unique directed edges: {}\n- Density: {}\n- Reciprocal-edge ratio: {}\n- Mean in-degree: {}\n- Median in-degree: {}\n- Mean out-degree: {}\n- Median out-degree: {}\n- Weakly connected components: {}\n- Component sizes: {}",
        m.nodes.len(),
        a.link_instances,
        m.edges.len(),
        f6(a.density),
        f6(a.reciprocal),
        f6(a.mean_in),
        f6(a.median_in),
        f6(a.mean_out),
        f6(a.median_out),
        a.components.len(),
        if sizes.is_empty() { "none".to_string() } else { sizes.join(", ") },
    ));

    let s = |v: &Value, k: &str| escape_inline(v[k].as_str().unwrap_or(""));
    let broken = m
        .broken
        .iter()
        .map(|b| {
            format!(
                "- {} ({}); target {}; path {}; text {}",
                s(b, "source_id"),
                s(b, "source_path"),
                s(b, "target"),
                s(b, "target_path"),
                s(b, "text")
            )
        })
        .collect();
    let problems = m
        .problems
        .iter()
        .map(|p| {
            format!(
                "- {} ({}): {}: {}",
                s(p, "concept_id"),
                s(p, "path"),
                s(p, "kind"),
                s(p, "message")
            )
        })
        .collect();
    let others: Vec<String> = a
        .components
        .iter()
        .skip(1)
        .map(|c| {
            format!(
                "- {}",
                c.iter().map(|id| label(id)).collect::<Vec<_>>().join(", ")
            )
        })
        .collect();
    out.push(
        [
            "## Graph health".to_string(),
            "These lists are diagnostic signals, not quotas. Authoring rules permit notes with no outbound links.".to_string(),
            section("Broken links", broken),
            section("Problems", problems),
            section("Orphans", labels(&a.orphans)),
            section("Zero inbound", labels(&a.zero_in)),
            section("Zero outbound", labels(&a.zero_out)),
            format!(
                "### Other component memberships\n\nLargest-component membership is omitted.\n\n{}",
                if others.is_empty() { "None.".to_string() } else { others.join("\n") }
            ),
        ]
        .join("\n\n"),
    );

    let ranking = |rows: &[(String, f64)]| {
        rows.iter()
            .enumerate()
            .map(|(i, (id, v))| format!("{}. {} — {}", i + 1, label(id), f6(*v)))
            .collect()
    };
    out.push(format!(
        "## High-centrality concepts\n\nA high-centrality concept may be a foundational hub or an over-broad note behaving like a forbidden hub. Rankings use verbatim OKF PageRank and inbound link count.\n\n{}\n\n{}",
        section("Top by PageRank", ranking(&a.top_pagerank)),
        section("Top by inbound degree", ranking(&a.top_inbound)),
    ));

    let mut bridges = "## Bridge concepts\n\nArticulation points on the undirected unique-edge projection, and the regions they connect.".to_string();
    if a.articulation.is_empty() {
        bridges.push_str("\n\nNone observed.");
    }
    for (id, regions) in &a.articulation {
        bridges.push_str(&format!("\n\n### {}\n", label(id)));
        for r in regions {
            let members: Vec<String> = r.iter().map(|id| label(id)).collect();
            bridges.push_str(&format!("\n- Region ({}): {}", r.len(), members.join(", ")));
        }
    }
    out.push(bridges);

    let inspect = |heading: &str, prose: String, cmd: String| {
        format!("### {heading}\n\n{prose}\n\n```sh\n{cmd}\n```")
    };
    let mut blocks = Vec::new();
    if let Some((id, _)) = a.articulation.first() {
        let heading = if a.articulation.len() == 1 {
            "Sole component bridge"
        } else {
            "Articulation point"
        };
        blocks.push(inspect(
            heading,
            format!("Inspect the neighborhood of {}.", label(id)),
            format!("okf graph --bundle {name} --concept {id} --depth 2"),
        ));
    }
    let outbound: HashMap<&str, u64> = m
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.outbound))
        .collect();
    if let Some((id, _)) = a
        .top_pagerank
        .iter()
        .find(|(id, _)| outbound.get(id.as_str()) == Some(&0))
    {
        blocks.push(inspect(
            "High-PageRank concept with no outbound links",
            format!("Inspect the content around {}.", label(id)),
            format!("okf context --bundle {name} --seed {id}"),
        ));
    }
    if let Some(id) = a.orphans.first() {
        blocks.push(inspect(
            &format!("Orphans ({})", a.orphans.len()),
            format!("Inspect the first orphan, {}.", label(id)),
            format!("okf context --bundle {name} --seed {id}"),
        ));
    }
    if let Some(id) = m.broken.first().and_then(|b| b["source_id"].as_str()) {
        blocks.push(inspect(
            "Broken link",
            format!("Inspect the neighborhood of {}.", label(id)),
            format!("okf graph --bundle {name} --concept {id} --depth 2"),
        ));
    }
    let header = "## Suggested inspections\n\nCondition-driven follow-up commands. One command per observed condition.";
    out.push(if blocks.is_empty() {
        format!("{header}\n\nNone observed.")
    } else {
        format!("{header}\n\n{}", blocks.join("\n\n"))
    });
    out.push("## Communities\n\nCommunity analysis is deferred until CCP-260.".to_string());
    out.join("\n\n") + "\n"
}

/// One `SUMMARY.md` table row (also the `--json` row object).
pub fn summary_row(m: &Model, a: &Analysis) -> Value {
    let n = m.nodes.len();
    let pct = |k: usize| {
        if n > 0 {
            100.0 * k as f64 / n as f64
        } else {
            0.0
        }
    };
    json!({
        "bundle": m.name,
        "concepts": n,
        "unique_links": m.edges.len(),
        "components": a.components.len(),
        "largest_component_coverage": a.components.first().map_or(0.0, |c| if n > 0 { c.len() as f64 / n as f64 } else { 0.0 }),
        "orphans": a.orphans.len(),
        "percent_zero_inbound": pct(a.zero_in.len()),
        "percent_zero_outbound": pct(a.zero_out.len()),
        "broken_links_and_problems": m.broken.len() + m.problems.len(),
        "top_central_concept": a.top_pagerank.first().map_or("", |t| t.0.as_str()),
        "articulation_point_count": a.articulation.len(),
    })
}

const COLUMNS: [(&str, &str); 11] = [
    ("bundle", "Bundle"),
    ("concepts", "Concepts"),
    ("unique_links", "Unique links"),
    ("components", "Components"),
    ("largest_component_coverage", "Largest-component coverage"),
    ("orphans", "Orphans"),
    ("percent_zero_inbound", "%zero-inbound"),
    ("percent_zero_outbound", "%zero-outbound"),
    ("broken_links_and_problems", "Broken links/problems"),
    ("top_central_concept", "Top central concept"),
    ("articulation_point_count", "Articulation-point count"),
];

pub fn render_summary(
    rows: &[Value],
    p: &Provenance,
    configured: &[String],
    selected: &[String],
) -> String {
    let cell = |s: &str| escape_inline(s).replace('|', "\\|");
    let mut out = vec![
        "# Graph report summary".to_string(),
        format!(
            "- Generated at: {}\n- OKF version: {}",
            escape_inline(&p.generated_at),
            escape_inline(&p.version)
        ),
    ];
    if selected != configured {
        out.push(format!(
            "This summary covers a selected subset of configured bundles: {}. Configured bundles: {}.",
            escape_inline(&selected.join(", ")),
            escape_inline(&configured.join(", "))
        ));
    }
    let mut table = vec![
        format!("| {} |", COLUMNS.map(|c| cell(c.1)).join(" | ")),
        format!("| {} |", ["---"; 11].join(" | ")),
    ];
    for r in rows {
        let cells = COLUMNS.map(|(k, _)| match &r[k] {
            Value::Number(n) if n.is_f64() => f6(n.as_f64().unwrap_or(0.0)),
            Value::String(s) => cell(s),
            v => v.to_string(),
        });
        table.push(format!("| {} |", cells.join(" | ")));
    }
    out.push(table.join("\n"));
    let mut groups = Vec::new();
    for (k, heading) in [
        ("components", "Most components"),
        ("orphans", "Most orphans"),
        (
            "broken_links_and_problems",
            "Most broken links and problems",
        ),
        ("articulation_point_count", "Most articulation points"),
    ] {
        let mut ranked: Vec<(u64, &str)> = rows
            .iter()
            .map(|r| {
                (
                    r[k].as_u64().unwrap_or(0),
                    r["bundle"].as_str().unwrap_or(""),
                )
            })
            .collect();
        if ranked.iter().all(|(v, _)| *v == 0) {
            continue;
        }
        ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));
        let lines: Vec<String> = ranked
            .iter()
            .enumerate()
            .map(|(i, (v, b))| format!("{}. {} — {v}", i + 1, escape_inline(b)))
            .collect();
        groups.push(format!("### {heading}\n\n{}", lines.join("\n")));
    }
    if !groups.is_empty() {
        out.push(format!("## Attention\n\n{}", groups.join("\n\n")));
    }
    out.join("\n\n") + "\n"
}

/// Refuse unless `path` resolves strictly under `output` and outside every
/// forbidden root (so a leftover symlink into a bundle is never followed).
fn guard(path: &Path, output: &Path, forbidden: &[PathBuf]) -> Result<(), String> {
    let resolved = resolve(path);
    if resolved == output || !resolved.starts_with(output) {
        return Err(format!(
            "path {} is not a strict descendant of output_dir {}",
            resolved.display(),
            output.display()
        ));
    }
    if let Some(root) = forbidden.iter().find(|r| resolved.starts_with(r)) {
        return Err(format!(
            "path {} is equal to or inside forbidden path {}",
            resolved.display(),
            root.display()
        ));
    }
    Ok(())
}

fn write(path: &Path, text: &str, output: &Path, forbidden: &[PathBuf]) -> Result<(), String> {
    guard(path, output, forbidden)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::write(path, text).map_err(|e| format!("Could not write {}: {e}", path.display()))
}

fn unlink(path: &Path, output: &Path, forbidden: &[PathBuf]) -> Result<(), String> {
    if path.symlink_metadata().is_err() {
        return Ok(());
    }
    guard(path, output, forbidden)?;
    std::fs::remove_file(path).map_err(|e| format!("Could not remove {}: {e}", path.display()))
}

/// The run: returns the `--json` result, or an error for exit 2.
pub fn run(cfg: &Config, names: &[String], output: Option<&Path>) -> Result<Value, String> {
    let mut configured: Vec<String> = cfg.bundles.iter().map(|b| b.name.clone()).collect();
    configured.sort();
    let selected: Vec<String> = if names.is_empty() {
        configured.clone()
    } else {
        let unknown: BTreeSet<&String> = names.iter().filter(|n| cfg.bundle(n).is_none()).collect();
        if !unknown.is_empty() {
            let available = if configured.is_empty() {
                "(none)".to_string()
            } else {
                configured.join(", ")
            };
            let unknown: Vec<&str> = unknown.into_iter().map(String::as_str).collect();
            return Err(format!(
                "Unknown bundle(s): {}. Available: {available}",
                unknown.join(", ")
            ));
        }
        names
            .iter()
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    };
    let mut forbidden: Vec<PathBuf> = cfg
        .bundles
        .iter()
        .map(|b| resolve(&b.bundle_root))
        .collect();
    forbidden.push(resolve(&cfg.project_root.join("fleeting")));
    let target = output.map_or_else(
        || cfg.project_root.join("wiki-graph-out"),
        Path::to_path_buf,
    );
    let out_dir = resolve(&target);
    if let Some(root) = forbidden.iter().find(|r| out_dir.starts_with(r)) {
        return Err(if output.is_none() {
            format!(
                "Default output directory {} is inside a configured bundle root or fleeting/. Pass --output outside authoring surfaces.",
                target.display()
            )
        } else {
            format!(
                "output_dir {} is equal to or inside forbidden path {}",
                out_dir.display(),
                root.display()
            )
        });
    }

    // Remove stale artifacts first so a dropped bundle leaves nothing behind.
    unlink(&out_dir.join("SUMMARY.md"), &out_dir, &forbidden)?;
    if let Ok(children) = std::fs::read_dir(&out_dir) {
        for child in children.flatten().map(|c| c.path()).filter(|c| c.is_dir()) {
            for name in ["GRAPH_REPORT.md", "graph.json"] {
                unlink(&child.join(name), &out_dir, &forbidden)?;
            }
        }
    }

    let (date_time, _) = crate::write::now_utc();
    let provenance = Provenance {
        generated_at: format!("{}T{}Z", &date_time[..10], &date_time[11..19]),
        version: format!("okf-rs {}", env!("CARGO_PKG_VERSION")),
    };
    let mut rows = Vec::new();
    let mut written = Vec::new();
    for name in &selected {
        let bundle = cfg.bundle(name).expect("selected names are configured");
        let m = model(bundle);
        let a = analyze(&m);
        let dir = out_dir.join(name);
        let report = dir.join("GRAPH_REPORT.md");
        let json_path = dir.join("graph.json");
        write(
            &report,
            &render_report(&m, &a, &provenance),
            &out_dir,
            &forbidden,
        )?;
        let mut text = serde_json::to_string_pretty(&graph_json(&m, &a)).unwrap_or_default();
        text.push('\n');
        write(&json_path, &text, &out_dir, &forbidden)?;
        rows.push(summary_row(&m, &a));
        written.extend([report, json_path]);
    }
    let summary = out_dir.join("SUMMARY.md");
    write(
        &summary,
        &render_summary(&rows, &provenance, &configured, &selected),
        &out_dir,
        &forbidden,
    )?;
    written.push(summary);
    Ok(json!({
        "is_subset": selected != configured,
        "problems": [],
        "rows": rows,
        "selected_bundle_names": selected,
        "written_paths": written.iter().map(|p| p.display().to_string()).collect::<Vec<_>>(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adj<'a>(
        edges: &[(&'a str, &'a str)],
        nodes: &[&'a str],
    ) -> BTreeMap<&'a str, BTreeSet<&'a str>> {
        let mut a: BTreeMap<&str, BTreeSet<&str>> =
            nodes.iter().map(|n| (*n, BTreeSet::new())).collect();
        for (s, t) in edges {
            a.get_mut(s).unwrap().insert(t);
            a.get_mut(t).unwrap().insert(s);
        }
        a
    }

    #[test]
    fn cut_vertices_on_path_star_and_cycle() {
        let path = adj(&[("a", "b"), ("b", "c"), ("c", "d")], &["a", "b", "c", "d"]);
        assert_eq!(cut_vertices(&path), ["b", "c"].map(String::from).into());
        let star = adj(&[("h", "x"), ("h", "y"), ("h", "z")], &["h", "x", "y", "z"]);
        assert_eq!(cut_vertices(&star), ["h"].map(String::from).into());
        let cycle = adj(&[("a", "b"), ("b", "c"), ("c", "a")], &["a", "b", "c"]);
        assert!(cut_vertices(&cycle).is_empty());
        let members: Vec<String> = ["a", "b", "c", "d"].map(String::from).into();
        assert_eq!(
            regions(&members, Some("b"), &path),
            vec![vec!["c".to_string(), "d".into()], vec!["a".into()]]
        );
    }

    #[test]
    fn median_of_even_count_averages() {
        assert_eq!(mean_median(vec![1, 4, 2, 3]), (2.5, 2.5));
    }
}
