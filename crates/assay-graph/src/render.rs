//! Output for graphs (reference §17): text for the terminal, DOT and Mermaid for other tools,
//! JSON, and SVG or a self-contained HTML page with layouts computed here. Nothing depends on
//! an external layout engine, so the same graph is always the same picture.

use crate::contract_map::{self, ContractMap};
use crate::flow::{self, Flow};
use crate::graph::{Edge, Graph, Mark, Node, Table};
use std::collections::BTreeMap;
use std::fmt::Write;

pub(crate) fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

// ---------------------------------------------------------------- text

pub fn text(g: &Graph) -> String {
    let mut o = String::new();
    let _ = writeln!(o, "== {}", g.title);
    match g.view {
        "machines" => {
            let mut by: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
            for e in &g.edges {
                by.entry(&e.from).or_default().push(&e.to);
            }
            let w = g.nodes.iter().map(|n| n.id.len()).max().unwrap_or(0);
            for n in &g.nodes {
                if let Some(to) = by.get(n.id.as_str()) {
                    let _ = writeln!(o, "  {:w$} -> {}", n.id, to.join(" | "));
                }
            }
            if g.edges.is_empty() && g.table.is_none() {
                let _ =
                    writeln!(o, "  states: {}", g.nodes.iter().map(|n| n.id.as_str()).collect::<Vec<_>>().join(", "));
            }
            for (k, what) in [("initial", "start (no way in)"), ("terminal", "end (no way out)")] {
                let list: Vec<&str> = g.nodes.iter().filter(|n| n.kind == k).map(|n| n.id.as_str()).collect();
                if !list.is_empty() {
                    let _ = writeln!(o, "  {what}: {}", list.join(", "));
                }
            }
            if let Some(t) = &g.table {
                o.push_str(&grid_text(t));
            }
        }
        "layers" => {
            for (i, n) in g.nodes.iter().enumerate() {
                let _ = writeln!(o, "  {}. {}: {}", i + 1, n.label, n.note.as_deref().unwrap_or(""));
            }
        }
        "matrix" => o.push_str(&matrix_text(g)),
        "navigation" => {
            let site = sitemap(g);
            for (id, depth, also) in &site.rows {
                let n = g.nodes.iter().find(|n| n.id == *id).unwrap();
                let via = g
                    .edges
                    .iter()
                    .find(|e| e.to == *id && site.parent.get(id.as_str()) == Some(&e.from.as_str()))
                    .map(|e| format!(" via {}()", e.label))
                    .unwrap_or_default();
                let _ = writeln!(
                    o,
                    "  {}{}{} [{}]{}{}{}",
                    "  ".repeat(*depth),
                    if *depth > 0 { "→ " } else { "" },
                    id,
                    n.note.as_deref().unwrap_or(""),
                    if n.kind == "entry" { " (entry)" } else { "" },
                    via,
                    if also.is_empty() { String::new() } else { format!("; also from {}", also.join(", ")) }
                );
            }
            if !site.lost.is_empty() {
                let _ = writeln!(o, "  not reachable: {}", site.lost.join(", "));
            }
        }
        "interfaces" => {
            if let Some(t) = &g.table {
                for r in &t.rows {
                    let _ = writeln!(
                        o,
                        "  {}{}",
                        r[0].text,
                        r[0].note.as_ref().map(|n| format!(": {n}")).unwrap_or_default()
                    );
                    for (h, c) in t.head.iter().zip(r.iter()).skip(1) {
                        if !c.text.is_empty() {
                            let _ = writeln!(o, "      {}: {}", h.to_lowercase(), c.text.replace('\n', "; "));
                        }
                    }
                }
            }
        }
        "forms" => {
            if let Some(t) = &g.table {
                for r in &t.rows {
                    if !r[0].text.is_empty() {
                        let _ = writeln!(o, "  {}.{}", r[0].text, r[1].text);
                    }
                    let _ = writeln!(
                        o,
                        "      {} <- {}{}",
                        r[2].text.replace('`', ""),
                        r[3].text.replace('`', ""),
                        if r[4].text.is_empty() {
                            String::new()
                        } else {
                            format!("  {}", r[4].text.replace('\n', "; "))
                        }
                    );
                }
            }
        }
        "screens" => {
            if let Some(t) = &g.table {
                for r in &t.rows {
                    let mut parts = vec![format!("opened by {}", r[1].text)];
                    if !r[2].text.is_empty() {
                        parts.push(format!("offers {}", r[2].text));
                    }
                    if !r[3].text.is_empty() {
                        parts.push(format!("actions {}", r[3].text.replace('\n', ", ")));
                    }
                    let _ = writeln!(
                        o,
                        "  {}: {}{}",
                        r[0].text,
                        parts.join("; "),
                        if r[4].text.is_empty() {
                            String::new()
                        } else {
                            format!("  {}", r[4].text.replace('\n', "; "))
                        }
                    );
                }
            }
            let api: Vec<String> = g
                .nodes
                .iter()
                .filter(|n| n.kind == "interface")
                .map(|n| format!("{} needs {}", n.id, n.note.as_deref().unwrap_or("no permission")))
                .collect();
            if !api.is_empty() {
                let _ = writeln!(o, "  API: {}", api.join("; "));
            }
        }
        _ => {
            for gr in &g.groups {
                let list: Vec<&str> =
                    g.nodes.iter().filter(|n| n.group.as_deref() == Some(gr)).map(|n| n.label.as_str()).collect();
                if !list.is_empty() && gr != "Not connected" {
                    let _ = writeln!(o, "  [{gr}] {}", list.join(", "));
                }
            }
            for k in ["interface", "external", "store"] {
                let list: Vec<String> =
                    g.nodes.iter().filter(|n| n.kind == k && n.group.is_none()).map(|n| n.label.clone()).collect();
                if !list.is_empty() {
                    let _ = writeln!(o, "  {k}s: {}", list.join(", "));
                }
            }
            let mut by: BTreeMap<&str, Vec<&Edge>> = BTreeMap::new();
            for e in &g.edges {
                by.entry(&e.from).or_default().push(e);
            }
            for n in &g.nodes {
                let Some(es) = by.get(n.id.as_str()) else { continue };
                let parts: Vec<String> = es
                    .iter()
                    .map(|e| match e.kind {
                        "writes" | "reads" if !e.label.is_empty() => format!("{} {} [{}]", e.kind, e.to, e.label),
                        "net" => format!("calls {}", e.to),
                        _ => format!("{} {}", e.kind, e.to),
                    })
                    .collect();
                let _ = writeln!(o, "  {}: {}", n.id, parts.join("; "));
            }
        }
    }
    for f in &g.findings {
        let _ = writeln!(o, "  {f}");
    }
    o
}

/// An action × state grid for the terminal: states numbered across the top.
fn grid_text(t: &Table) -> String {
    let mut o = String::new();
    let states = &t.head[2..];
    let _ = writeln!(
        o,
        "  states: {}",
        states.iter().enumerate().map(|(i, s)| format!("{} {s}", i + 1)).collect::<Vec<_>>().join(", ")
    );
    let w = t.rows.iter().map(|r| r[0].text.chars().count()).max().unwrap_or(0).max(6);
    let _ = writeln!(
        o,
        "  {:w$}  {}  calls",
        "action",
        (1..=states.len()).map(|i| format!("{i:>2}")).collect::<Vec<_>>().join(" ")
    );
    for r in &t.rows {
        let cells: Vec<String> =
            r[2..].iter().map(|c| format!("{:>2}", if c.text.is_empty() { "." } else { c.text.as_str() })).collect();
        let _ = writeln!(o, "  {:w$}  {}  {}", r[0].text, cells.join(" "), r[1].text);
    }
    let _ = writeln!(o, "  ({})", t.key.replace("blank", "."));
    o
}

fn matrix_text(g: &Graph) -> String {
    let mut o = String::new();
    let n = g.nodes.len();
    let idx: BTreeMap<&str, usize> = g.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let mut cells = vec![vec![None; n]; n];
    for e in &g.edges {
        if let (Some(&a), Some(&b)) = (idx.get(e.from.as_str()), idx.get(e.to.as_str())) {
            cells[a][b] = Some((e.weight, e.mark == Mark::Bad));
        }
    }
    let w = g.nodes.iter().map(|n| n.id.len()).max().unwrap_or(0);
    let _ = writeln!(o, "  {:w$}     {}", "", (1..=n).map(|i| format!("{:>4}", i)).collect::<String>());
    for (i, row) in cells.iter().enumerate() {
        let line: String = row
            .iter()
            .enumerate()
            .map(|(j, c)| match c {
                _ if i == j => "   \\".to_string(),
                None => "   .".to_string(),
                Some((v, true)) => format!("{:>4}", format!("{}!", v.min(&999))),
                Some((v, false)) => format!("{:>4}", v.min(&9999)),
            })
            .collect();
        let _ = writeln!(o, "  {:w$} {:>3} {line}", g.nodes[i].id, i + 1);
    }
    o.push_str("  (row depends on column; ! goes up a layer)\n");
    o
}

// ---------------------------------------------------------------- DOT and Mermaid

fn ident(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect()
}

fn dot_esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

fn mermaid_label(s: &str) -> String {
    s.replace('"', "'").replace('\r', "").replace('\n', "<br/>")
}

fn mermaid_comment(s: &str) -> String {
    s.replace('\r', "").replace('\n', " ")
}

pub fn dot(g: &Graph) -> String {
    let mut o = String::new();
    let rank = if g.view == "layers" { "TB" } else { "LR" };
    let _ = writeln!(o, "digraph {} {{\n  label=\"{}\"; labelloc=t; rankdir={rank};\n  node [shape=box, style=rounded, fontname=\"Helvetica\"];", ident(&g.name), dot_esc(&g.title));
    let node = |n: &Node| {
        let mut a = vec![format!(
            "label=\"{}{}\"",
            dot_esc(&n.label),
            n.note.as_ref().map(|t| format!("\\n{}", dot_esc(t))).unwrap_or_default()
        )];
        if n.mark == Mark::Bad {
            a.push("color=red, fontcolor=red".into());
        }
        if n.kind == "terminal" {
            a.push("peripheries=2".into());
        }
        format!("\"{}\" [{}];", dot_esc(&n.id), a.join(", "))
    };
    for (i, gr) in g.groups.iter().enumerate() {
        let ns: Vec<&Node> = g.nodes.iter().filter(|n| n.group.as_deref() == Some(gr)).collect();
        if !ns.is_empty() {
            let _ = writeln!(o, "  subgraph cluster_{i} {{ label=\"{}\";", dot_esc(gr));
            for n in ns {
                let _ = writeln!(o, "    {}", node(n));
            }
            o.push_str("  }\n");
        }
    }
    for n in g.nodes.iter().filter(|n| n.group.as_ref().is_none_or(|gr| !g.groups.contains(gr))) {
        let _ = writeln!(o, "  {}", node(n));
    }
    for e in &g.edges {
        let mut a = Vec::new();
        if !e.label.is_empty() && e.label != e.kind {
            a.push(format!("label=\"{}\"", dot_esc(&e.label)));
        }
        if e.mark == Mark::Bad {
            a.push("color=red, fontcolor=red".into());
        }
        if e.weight > 1 {
            a.push(format!("penwidth={:.1}", 1.0 + (e.weight as f64).log2() / 2.0));
        }
        if matches!(e.kind, "provides" | "net" | "opens") {
            a.push("style=dashed".into());
        }
        let _ = writeln!(
            o,
            "  \"{}\" -> \"{}\"{};",
            dot_esc(&e.from),
            dot_esc(&e.to),
            if a.is_empty() { String::new() } else { format!(" [{}]", a.join(", ")) }
        );
    }
    o.push_str("}\n");
    o
}

pub fn mermaid(g: &Graph) -> String {
    let mut o = String::from(if g.view == "layers" { "flowchart TB\n" } else { "flowchart LR\n" });
    let _ = writeln!(o, "  %% {}", mermaid_comment(&g.title));
    let node = |n: &Node| {
        format!(
            "{}[\"{}{}\"]",
            ident(&n.id),
            mermaid_label(&n.label),
            n.note.as_ref().map(|t| format!("<br/>{}", mermaid_label(t))).unwrap_or_default()
        )
    };
    for gr in &g.groups {
        let ns: Vec<&Node> = g.nodes.iter().filter(|n| n.group.as_deref() == Some(gr)).collect();
        if !ns.is_empty() {
            let _ = writeln!(o, "  subgraph {}[\"{}\"]", ident(&format!("g_{gr}")), mermaid_label(gr));
            for n in ns {
                let _ = writeln!(o, "    {}", node(n));
            }
            o.push_str("  end\n");
        }
    }
    for n in g.nodes.iter().filter(|n| n.group.as_ref().is_none_or(|gr| !g.groups.contains(gr))) {
        let _ = writeln!(o, "  {}", node(n));
    }
    let mut bad = Vec::new();
    for (i, e) in g.edges.iter().enumerate() {
        let arrow = if matches!(e.kind, "provides" | "net" | "opens") { "-.->" } else { "-->" };
        let label = if !e.label.is_empty() && e.label != e.kind {
            format!("|\"{}\"|", mermaid_label(&e.label))
        } else {
            String::new()
        };
        let _ = writeln!(o, "  {} {arrow}{label} {}", ident(&e.from), ident(&e.to));
        if e.mark == Mark::Bad {
            bad.push(i.to_string());
        }
    }
    let bad_nodes: Vec<String> = g.nodes.iter().filter(|n| n.mark == Mark::Bad).map(|n| ident(&n.id)).collect();
    if !bad.is_empty() {
        let _ = writeln!(o, "  linkStyle {} stroke:#d33,color:#d33", bad.join(","));
    }
    if !bad_nodes.is_empty() {
        let _ = writeln!(o, "  classDef bad stroke:#d33,color:#d33\n  class {} bad", bad_nodes.join(","));
    }
    o
}

pub fn json(gs: &[Graph]) -> String {
    serde_json::to_string_pretty(gs).unwrap_or_default() + "\n"
}

// ---------------------------------------------------------------- SVG

pub(crate) const STYLE: &str = "
.a-bg{fill:var(--surface)}.a-node{fill:var(--surface);stroke:var(--line)}.a-node.bad{stroke:var(--bad);stroke-width:2}
.a-node.initial{stroke-width:2.2}.a-band{fill:var(--band);stroke:none}.a-chip{fill:var(--surface);stroke:var(--line)}
.a-t{fill:var(--ink);font:12px ui-sans-serif,system-ui,sans-serif}.a-s{fill:var(--muted);font:10.5px ui-sans-serif,system-ui,sans-serif}
.a-h{fill:var(--ink);font:600 12px ui-sans-serif,system-ui,sans-serif}.a-bad{fill:var(--bad)}
.a-e{fill:none;stroke:var(--edge);stroke-width:1.3}.a-e.bad{stroke:var(--bad);stroke-width:2.2}.a-e.dash{stroke-dasharray:4 3}
.a-e.faint{stroke-opacity:.35}.a-e.dot{stroke-dasharray:1.5 3}.a-chip.dim{stroke-dasharray:3 2}.a-b{font-weight:600}.a-ar{fill:var(--edge)}.a-ar.bad{fill:var(--bad)}
.a-halo{fill:none;stroke:var(--surface);stroke-width:4px;stroke-linejoin:round}.a-dot{fill:var(--ink)}.a-ring{fill:var(--surface);stroke:var(--ink);stroke-width:1.3}.a-e.law{stroke:var(--accent);stroke-dasharray:7 2 1.5 2}.a-node.far{fill:var(--band);stroke-dasharray:3 2}.a-c{fill:var(--accent)}.a-c.bad{fill:var(--bad)}.a-diag{fill:var(--band)}.a-g{fill:none;stroke:var(--muted);stroke-width:1}
";

pub(crate) const TOKENS: &str = ":root{--surface:#ffffff;--ink:#1d1d1f;--muted:#6b6b73;--line:#9a9aa3;--edge:#7a7a85;--band:#eef0f4;--accent:#3a6ea5;--bad:#c62828;--good:#2e7d32;--page:#f7f7f9}
@media (prefers-color-scheme: dark){:root:not([data-theme=\"light\"]){--surface:#1e1f24;--ink:#ececf1;--muted:#a0a0ab;--line:#6b6b76;--edge:#8d8d99;--band:#2a2c33;--accent:#7fb0e6;--bad:#ff6b6b;--good:#7bd88f;--page:#141519}}
:root[data-theme=\"dark\"]{--surface:#1e1f24;--ink:#ececf1;--muted:#a0a0ab;--line:#6b6b76;--edge:#8d8d99;--band:#2a2c33;--accent:#7fb0e6;--bad:#ff6b6b;--good:#7bd88f;--page:#141519}";

pub(crate) struct Svg {
    pub(crate) w: f64,
    pub(crate) h: f64,
    pub(crate) body: String,
}

impl Svg {
    pub(crate) fn new() -> Self {
        Svg { w: 0.0, h: 0.0, body: String::new() }
    }
    #[allow(clippy::too_many_arguments)] // an SVG rectangle: position, size, style and title
    pub(crate) fn rect(&mut self, x: f64, y: f64, w: f64, h: f64, class: &str, rx: f64, title: Option<&str>) {
        let t = title.map(|t| format!("<title>{}</title>", esc(t))).unwrap_or_default();
        let _ = write!(self.body, "<rect class=\"{class}\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w:.1}\" height=\"{h:.1}\" rx=\"{rx}\">{t}</rect>");
    }
    pub(crate) fn text(&mut self, x: f64, y: f64, class: &str, anchor: &str, s: &str) {
        text_el(&mut self.body, x, y, class, anchor, s);
    }
    pub(crate) fn path(&mut self, d: &str, class: &str, arrow: bool, title: Option<&str>) {
        let m = if arrow {
            if class.contains("bad") {
                " marker-end=\"url(#arb)\""
            } else {
                " marker-end=\"url(#ar)\""
            }
        } else {
            ""
        };
        let t = title.map(|t| format!("<title>{}</title>", esc(t))).unwrap_or_default();
        let _ = write!(self.body, "<path class=\"{class}\" d=\"{d}\"{m}>{t}</path>");
    }
    /// A key under the drawing: a sample of each kind of line or box, and what it means.
    pub(crate) fn legend(&mut self, items: &[(&str, &str)]) {
        if items.is_empty() {
            return;
        }
        let width = self.w.max(420.0);
        let (mut x, mut y) = (12.0, self.h + 10.0);
        for (k, label) in items {
            let w = 40.0 + label.chars().count() as f64 * 5.9 + 16.0;
            if x + w > width && x > 12.0 {
                x = 12.0;
                y += 20.0;
            }
            match *k {
                "start" => start_mark(&mut self.body, x + 6.0, y + 7.0, x + 30.0),
                "end" => end_mark(&mut self.body, x, y + 7.0, x + 24.0),
                "box" | "thick" | "double" | "badbox" | "dim" | "far" => {
                    let class = match *k {
                        "far" => "a-node far",
                        "thick" => "a-node initial",
                        "badbox" => "a-node bad",
                        "dim" => "a-chip dim",
                        _ => "a-node",
                    };
                    self.rect(x, y, 30.0, 14.0, class, 3.0, None);
                    if *k == "double" {
                        self.rect(x + 2.5, y + 2.5, 25.0, 9.0, "a-node", 2.0, None);
                    }
                }
                _ => {
                    let class = match *k {
                        "dash" => "a-e dash",
                        "law" => "a-e law",
                        "dot" => "a-e dot",
                        "faint" => "a-e faint",
                        "bad" => "a-e bad",
                        _ => "a-e",
                    };
                    self.path(&format!("M{x:.1},{:.1} L{:.1},{:.1}", y + 7.0, x + 30.0, y + 7.0), class, true, None);
                }
            }
            self.text(x + 38.0, y + 11.0, "a-s", "start", label);
            x += w;
        }
        self.w = self.w.max(width);
        self.h = y + 24.0;
    }
    pub(crate) fn finish(self, label: &str, standalone: bool) -> String {
        let style = if standalone {
            format!("<style>{TOKENS}{STYLE}</style><rect class=\"a-bg\" width=\"100%\" height=\"100%\"/>")
        } else {
            String::new()
        };
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {:.0} {:.0}\" width=\"{:.0}\" role=\"img\" aria-label=\"{}\">{style}<defs><marker id=\"ar\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerUnits=\"userSpaceOnUse\" markerWidth=\"9\" markerHeight=\"9\" orient=\"auto-start-reverse\"><path class=\"a-ar\" d=\"M0,0L10,5L0,10z\"/></marker><marker id=\"arb\" viewBox=\"0 0 10 10\" refX=\"9\" refY=\"5\" markerUnits=\"userSpaceOnUse\" markerWidth=\"10\" markerHeight=\"10\" orient=\"auto-start-reverse\"><path class=\"a-ar bad\" d=\"M0,0L10,5L0,10z\"/></marker></defs>{}</svg>",
            self.w, self.h, self.w, esc(label), self.body
        )
    }
}

/// UML's initial pseudostate: a filled dot at (`x`, `y`) with an arrow to `to` (a state's left edge).
pub(crate) fn start_mark(out: &mut String, x: f64, y: f64, to: f64) {
    let _ = write!(out, "<circle class=\"a-dot\" cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"4.5\"/><path class=\"a-e\" d=\"M{:.1},{y:.1} L{to:.1},{y:.1}\" marker-end=\"url(#ar)\"/>", x + 4.5);
}

/// UML's final state: an arrow from `from` (a state's right edge) to a ringed dot at (`x`, `y`).
pub(crate) fn end_mark(out: &mut String, from: f64, y: f64, x: f64) {
    let _ = write!(out, "<path class=\"a-e\" d=\"M{from:.1},{y:.1} L{:.1},{y:.1}\" marker-end=\"url(#ar)\"/><circle class=\"a-ring\" cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"6\"/><circle class=\"a-dot\" cx=\"{x:.1}\" cy=\"{y:.1}\" r=\"3.3\"/>", x - 6.0);
}

/// A text element. With `a-halo`, an outline in the background colour is drawn first as its own
/// element, so the text stays legible over lines without relying on `paint-order`.
pub(crate) fn text_el(out: &mut String, x: f64, y: f64, class: &str, anchor: &str, s: &str) {
    if class.contains("a-halo") {
        let _ = write!(
            out,
            "<text class=\"{class}\" x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\" aria-hidden=\"true\">{}</text>",
            esc(s)
        );
    }
    let plain = class.replace(" a-halo", "");
    let _ = write!(out, "<text class=\"{plain}\" x=\"{x:.1}\" y=\"{y:.1}\" text-anchor=\"{anchor}\">{}</text>", esc(s));
}

/// Splits at `, ` or ` · ` into lines of about `n` characters.
pub(crate) fn wrap(s: &str, n: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for part in s.split_inclusive([',', '·']) {
        match lines.last_mut() {
            Some(l) if l.chars().count() + part.chars().count() <= n => l.push_str(part),
            _ => lines.push(part.trim_start().to_string()),
        }
    }
    lines
}

pub(crate) fn trunc(s: &str, n: usize) -> String {
    if n == 0 {
        return String::new();
    }
    if s.chars().count() <= n {
        s.to_string()
    } else if n == 1 {
        "…".to_string()
    } else {
        format!("{}…", s.chars().take(n - 1).collect::<String>())
    }
}

pub fn svg(g: &Graph, standalone: bool) -> String {
    svg_with(g, standalone, true)
}

/// `notes`: write each state's actions under it. The HTML page leaves them to the grid.
fn svg_with(g: &Graph, standalone: bool, notes: bool) -> String {
    let s = match g.view {
        "machines" => svg_machine(g, notes, notes),
        "layers" => svg_layers(g),
        "matrix" => svg_matrix(g),
        "screens" => svg_columns(g, &["Views", "API", "Permissions"], &[290.0, 290.0, 320.0]),
        "navigation" => svg_navigation(g),
        _ => svg_structure(g),
    };
    s.finish(&g.title, standalone)
}

/// A node's note as lines: `✗ …` lines (in red) first, each part wrapped to `n` characters.
fn note_lines(note: &str, n: usize) -> Vec<(String, bool)> {
    note.split('\n')
        .flat_map(|part| {
            let bad = part.starts_with('✗');
            wrap(part, n).into_iter().map(move |l| (l, bad))
        })
        .collect()
}

fn svg_machine(g: &Graph, notes: bool, key_too: bool) -> Svg {
    // Ranks: breadth first from the start states; anything unreached after them.
    let mut rank: BTreeMap<&str, usize> = BTreeMap::new();
    let mut queue: Vec<&str> = g.nodes.iter().filter(|n| n.kind == "initial").map(|n| n.id.as_str()).collect();
    for q in &queue {
        rank.insert(q, 0);
    }
    let mut i = 0;
    while i < queue.len() {
        let cur = queue[i];
        let r = rank[cur];
        for e in g.edges.iter().filter(|e| e.from == cur) {
            if !rank.contains_key(e.to.as_str()) {
                rank.insert(&e.to, r + 1);
                queue.push(&e.to);
            }
        }
        i += 1;
    }
    let mut next = rank.values().max().map_or(0, |m| m + 1);
    for n in &g.nodes {
        if !rank.contains_key(n.id.as_str()) {
            rank.insert(&n.id, next);
            next += 1;
        }
    }
    let (bw, bh, cw) = (140.0, 32.0, 190.0);
    // Notes wrap narrower than the box, so an arrow down its right edge stays clear of them.
    let lines: BTreeMap<&str, Vec<(String, bool)>> = g
        .nodes
        .iter()
        .map(|n| (n.id.as_str(), n.note.as_deref().filter(|_| notes).map(|t| note_lines(t, 21)).unwrap_or_default()))
        .collect();
    let most = lines.values().map(|l| l.len()).max().unwrap_or(0).min(5);
    let rh = (bh + 22.0 + most as f64 * 13.0).max(if notes { 70.0 } else { 56.0 });
    let mut pos: BTreeMap<&str, (f64, f64)> = BTreeMap::new();
    let mut rows: BTreeMap<usize, usize> = BTreeMap::new();
    for n in &g.nodes {
        let r = rank[n.id.as_str()];
        let k = rows.entry(r).or_insert(0);
        pos.insert(&n.id, (24.0 + r as f64 * cw, 30.0 + *k as f64 * rh));
        *k += 1;
    }
    let mut s = Svg::new();
    s.w = 24.0 + rows.len() as f64 * cw;
    s.h = 30.0 + rows.values().max().copied().unwrap_or(1) as f64 * rh;
    // Arrows between columns leave and arrive spread along the box's side, ordered by where the
    // other end is, so several into one state stay apart.
    let forward =
        |e: &&Edge| matches!((pos.get(e.from.as_str()), pos.get(e.to.as_str())), (Some(a), Some(b)) if b.0 > a.0 + 1.0);
    let port = |list: Vec<(&Edge, f64)>| -> BTreeMap<(String, String), f64> {
        let n = list.len();
        list.into_iter()
            .enumerate()
            .map(|(i, (e, _))| {
                (
                    (e.from.clone(), e.to.clone()),
                    if n == 1 { bh / 2.0 } else { 7.0 + (bh - 14.0) * i as f64 / (n - 1) as f64 },
                )
            })
            .collect()
    };
    let mut out_port: BTreeMap<(String, String), f64> = BTreeMap::new();
    let mut in_port: BTreeMap<(String, String), f64> = BTreeMap::new();
    for n in &g.nodes {
        let mut outs: Vec<(&Edge, f64)> =
            g.edges.iter().filter(forward).filter(|e| e.from == n.id).map(|e| (e, pos[e.to.as_str()].1)).collect();
        outs.sort_by(|a, b| a.1.total_cmp(&b.1));
        out_port.extend(port(outs));
        let mut ins: Vec<(&Edge, f64)> =
            g.edges.iter().filter(forward).filter(|e| e.to == n.id).map(|e| (e, pos[e.from.as_str()].1)).collect();
        ins.sort_by(|a, b| a.1.total_cmp(&b.1));
        in_port.extend(port(ins));
    }
    for e in &g.edges {
        let (Some(&(x1, y1)), Some(&(x2, y2))) = (pos.get(e.from.as_str()), pos.get(e.to.as_str())) else { continue };
        let key = (e.from.clone(), e.to.clone());
        let class = if e.mark == Mark::Bad { "a-e bad" } else { "a-e" };
        let title = format!("{} → {}", e.from, e.to);
        if e.from == e.to {
            let d = format!(
                "M{:.1},{:.1} C{:.1},{:.1} {:.1},{:.1} {:.1},{:.1}",
                x1 + bw * 0.62,
                y1,
                x1 + bw * 0.7,
                y1 - 26.0,
                x1 + bw * 0.95,
                y1 - 26.0,
                x1 + bw * 0.86,
                y1
            );
            s.path(&d, class, true, Some(&format!("{} → itself", e.from)));
        } else if (x2 - x1).abs() < 1.0 {
            // Same column: straight down (or up) the right edge, clear of the notes.
            let x = x1 + bw - 12.0;
            let (sy, ty) = if y2 > y1 { (y1 + bh, y2) } else { (y1, y2 + bh) };
            s.path(&format!("M{x:.1},{sy:.1} L{x:.1},{ty:.1}"), class, true, Some(&title));
        } else if x2 > x1 {
            let (sx, sy, tx, ty) = (
                x1 + bw,
                y1 + out_port.get(&key).copied().unwrap_or(bh / 2.0),
                x2,
                y2 + in_port.get(&key).copied().unwrap_or(bh / 2.0),
            );
            let d = format!("M{sx:.1},{sy:.1} C{:.1},{sy:.1} {:.1},{ty:.1} {tx:.1},{ty:.1}", sx + 24.0, tx - 24.0);
            s.path(&d, class, true, Some(&title));
        } else {
            // Back: under the boxes, dashed.
            let (sx, sy, tx, ty) = (x1 + bw / 2.0, y1 + bh, x2 + bw / 2.0, y2 + bh);
            let dip = sy.max(ty) + rh - bh - 6.0;
            let d = format!("M{sx:.1},{sy:.1} C{sx:.1},{dip:.1} {tx:.1},{dip:.1} {tx:.1},{ty:.1}");
            s.path(&d, &format!("{class} dash"), true, Some(&title));
            s.h = s.h.max(dip + 12.0);
        }
    }
    for n in &g.nodes {
        let (x, y) = pos[n.id.as_str()];
        let class = format!("a-node{}", if n.mark == Mark::Bad { " bad" } else { "" });
        s.rect(x, y, bw, bh, &class, 10.0, Some(&format!("{} ({})", n.id, n.kind)));
        // UML's markers: a start is entered from a filled dot, an end leads to a ringed one.
        let cy = y + bh / 2.0;
        if n.kind == "initial" {
            start_mark(&mut s.body, x - 14.0, cy, x);
        }
        if n.kind == "terminal" {
            end_mark(&mut s.body, x + bw, cy, x + bw + 16.0);
        }
        s.text(x + bw / 2.0, y + 20.0, "a-t", "middle", &trunc(&n.label, 21));
        let ls = &lines[n.id.as_str()];
        for (k, (line, bad)) in ls.iter().take(5).enumerate() {
            let more = k == 4 && ls.len() > 5;
            s.text(
                x + 4.0,
                y + bh + 14.0 + k as f64 * 13.0,
                if *bad { "a-s a-bad a-halo" } else { "a-s a-halo" },
                "start",
                if more { "…" } else { line },
            );
        }
    }
    // A key for what this drawing has, and only that.
    let mut key = Vec::new();
    if g.edges.iter().any(|e| pos.get(e.to.as_str()).map(|p| p.0) >= pos.get(e.from.as_str()).map(|p| p.0)) {
        key.push(("line", "transition"));
    }
    if g.edges.iter().any(|e| pos.get(e.to.as_str()).map(|p| p.0) < pos.get(e.from.as_str()).map(|p| p.0)) {
        key.push(("dash", "transition back"));
    }
    if g.nodes.iter().any(|n| n.kind == "initial") {
        key.push(("start", "start: no way in"));
    }
    if g.nodes.iter().any(|n| n.kind == "terminal") {
        key.push(("end", "end: no way out"));
    }
    if g.nodes.iter().any(|n| n.mark == Mark::Bad) {
        key.push(("badbox", "offers an action that's refused there"));
    }
    if key_too {
        s.legend(&key);
    } else {
        s.h += 6.0;
    }
    s
}

fn svg_structure(g: &Graph) -> Svg {
    let (cw, ch, gap) = (112.0, 24.0, 8.0);
    let linked = |id: &str| g.edges.iter().any(|e| e.from == id);
    let link_x = 18.0 + 2.0 * (cw + gap) + 14.0;
    let band_w = link_x + cw + 12.0 - 10.0;
    let mut s = Svg::new();
    let mut pos: BTreeMap<&str, (f64, f64, f64, f64)> = BTreeMap::new();
    let mut y = 10.0;
    let mut chips = String::new();
    let chip = |chips: &mut String, n: &Node, x: f64, y: f64, w: f64, class: &str| {
        let _ = write!(chips, "<rect class=\"{class}\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w}\" height=\"{ch}\" rx=\"5\"><title>{} ({})</title></rect><text class=\"a-s\" x=\"{:.1}\" y=\"{:.1}\" text-anchor=\"middle\">{}</text>", esc(&n.id), n.kind, x + w / 2.0, y + 16.0, esc(&trunc(&n.label, (w / 6.4) as usize)));
    };
    // Subsystems: a box for each component with something to draw, on the band's right edge so
    // its lines leave clear; the rest are only named, since a box would just repeat the list.
    let names_w = 2.0 * (cw + gap);
    for gr in g.groups.iter().filter(|gr| *gr != "Not connected") {
        let ns: Vec<&Node> = g.nodes.iter().filter(|n| n.group.as_deref() == Some(gr.as_str())).collect();
        if ns.is_empty() {
            continue;
        }
        let (lk, rest): (Vec<&Node>, Vec<&Node>) = ns.iter().partition(|n| linked(&n.id));
        let rest_names: Vec<&str> = rest.iter().map(|n| n.label.as_str()).collect();
        let text = wrap(&rest_names.join(", "), (names_w / 6.0) as usize);
        let h = (26.0 + text.len() as f64 * 14.0).max(if lk.is_empty() {
            0.0
        } else {
            22.0 + lk.len() as f64 * (ch + gap)
        }) + 8.0;
        s.rect(10.0, y, band_w, h, "a-band", 8.0, None);
        s.text(20.0, y + 18.0, "a-h", "start", gr);
        for (k, line) in text.iter().enumerate() {
            s.text(20.0, y + 34.0 + k as f64 * 14.0, "a-s", "start", line);
        }
        for (i, n) in lk.iter().enumerate() {
            let cy = y + 8.0 + i as f64 * (ch + gap);
            pos.insert(&n.id, (link_x, cy, cw, ch));
            chip(&mut chips, n, link_x, cy, cw, "a-node");
        }
        y += h + 8.0;
    }
    let left_h = y;
    // Right-hand columns: interfaces, then externals and stores.
    let cols: [(&[&str], &str, f64); 2] =
        [(&["interface"], "Interfaces", 90.0), (&["external", "store"], "Externals and stores", 200.0)];
    let mut x = band_w + 10.0;
    let mut right_h: f64 = 0.0;
    let mut iface_col = (0.0, 0.0, 0.0);
    for (kinds, head, before) in cols {
        let ns: Vec<&Node> = g.nodes.iter().filter(|n| kinds.contains(&n.kind) && n.group.is_none()).collect();
        if ns.is_empty() {
            continue;
        }
        x += before;
        let w = 168.0;
        s.text(x, 22.0, "a-h", "start", head);
        let mut bottom: f64 = 0.0;
        let mut ny = 34.0;
        for n in &ns {
            // An interface shows its operations under its name.
            let h = if n.note.is_some() { 36.0 } else { ch };
            pos.insert(&n.id, (x, ny, w, h));
            match &n.note {
                Some(ops) => {
                    let _ = write!(chips, "<rect class=\"a-node\" x=\"{x:.1}\" y=\"{ny:.1}\" width=\"{w}\" height=\"{h}\" rx=\"5\"><title>{}: {}</title></rect><text class=\"a-t\" x=\"{:.1}\" y=\"{:.1}\">{}</text><text class=\"a-s\" x=\"{:.1}\" y=\"{:.1}\">{}</text>", esc(&n.id), esc(ops), x + 8.0, ny + 15.0, esc(&trunc(&n.label, 24)), x + 8.0, ny + 29.0, esc(&trunc(ops, 28)));
                }
                None => chip(&mut chips, n, x, ny, w, "a-node"),
            }
            bottom = ny + h;
            ny += h + 10.0;
        }
        if head == "Interfaces" {
            iface_col = (x, w, bottom);
        }
        right_h = right_h.max(bottom + 10.0);
        x += w;
    }
    s.w = x + 12.0;
    let mut labels = String::new();
    let mut dips = 0.0;
    for e in &g.edges {
        let (Some(&(x1, y1, w1, h1)), Some(&(x2, y2, _, h2))) = (pos.get(e.from.as_str()), pos.get(e.to.as_str()))
        else {
            continue;
        };
        let (sx, sy, tx, ty) = (x1 + w1, y1 + h1 / 2.0, x2, y2 + h2 / 2.0);
        let class = match e.kind {
            "provides" => "a-e dash",
            "net" => "a-e dot",
            "uses" => "a-e faint",
            _ => "a-e",
        };
        let class = if e.mark == Mark::Bad { "a-e bad" } else { class };
        let title = format!(
            "{} {} {}{}",
            e.from,
            if e.kind == "net" { "calls" } else { e.kind },
            e.to,
            if matches!(e.kind, "writes" | "reads") { format!(" [{}]", e.label) } else { String::new() }
        );
        let (ix, iw, ib) = iface_col;
        let crosses = iw > 0.0 && sx < ix && tx > ix + iw;
        let d = if crosses {
            // A component straight to a store: under the interfaces, not behind them.
            let wy = ib + 18.0 + dips;
            dips += 10.0;
            let (ax, bx) = (ix - 10.0, ix + iw + 10.0);
            if matches!(e.kind, "writes" | "reads") {
                text_el(
                    &mut labels,
                    ix + iw / 2.0,
                    wy - 4.0,
                    "a-s a-halo",
                    "middle",
                    &format!("{} {}", e.kind, trunc(&e.label, 30)),
                );
            }
            right_h = right_h.max(wy + 10.0);
            format!("M{sx:.1},{sy:.1} C{:.1},{sy:.1} {:.1},{wy:.1} {ax:.1},{wy:.1} L{bx:.1},{wy:.1} C{:.1},{wy:.1} {:.1},{ty:.1} {tx:.1},{ty:.1}", (sx + ax) / 2.0, (sx + ax) / 2.0, (bx + tx) / 2.0, (bx + tx) / 2.0)
        } else {
            if matches!(e.kind, "writes" | "reads") && !e.label.is_empty() {
                text_el(
                    &mut labels,
                    sx + 6.0,
                    sy - 5.0,
                    "a-s a-halo",
                    "start",
                    &format!("{} {}", e.kind, trunc(&e.label, 30)),
                );
            }
            let mid = (sx + tx) / 2.0;
            format!("M{sx:.1},{sy:.1} C{mid:.1},{sy:.1} {mid:.1},{ty:.1} {tx:.1},{ty:.1}")
        };
        s.path(&d, class, true, Some(&title));
    }
    s.body.push_str(&chips);
    s.body.push_str(&labels);
    let mut y = left_h.max(right_h);
    // Declared, but nothing connects them: named, so nothing the spec declares is missing.
    let loose: Vec<&Node> = g.nodes.iter().filter(|n| n.group.as_deref() == Some("Not connected")).collect();
    if !loose.is_empty() {
        let mut lines = Vec::new();
        for (kind, head) in [("interface", "Interfaces"), ("external", "Externals"), ("store", "Stores")] {
            let ns: Vec<&str> = loose.iter().filter(|n| n.kind == kind).map(|n| n.label.as_str()).collect();
            if !ns.is_empty() {
                for (k, l) in
                    wrap(&format!("{head}: {}", ns.join(", ")), ((s.w - 40.0) / 6.0) as usize).into_iter().enumerate()
                {
                    lines.push((l, k == 0));
                }
            }
        }
        let h = 30.0 + lines.len() as f64 * 14.0;
        s.rect(10.0, y, s.w - 20.0, h, "a-band", 8.0, None);
        s.text(
            20.0,
            y + 18.0,
            "a-h",
            "start",
            "Not connected: declared, but no component provides, uses, writes or calls it",
        );
        for (k, (l, _)) in lines.iter().enumerate() {
            s.text(20.0, y + 34.0 + k as f64 * 14.0, "a-s", "start", l);
        }
        y += h + 4.0;
    }
    s.h = y + 4.0;
    let mut key = Vec::new();
    for (k, kind, what) in [
        ("line", "writes", "writes or reads a store (with its tables)"),
        ("dash", "provides", "provides an interface"),
        ("faint", "uses", "uses an interface"),
        ("dot", "net", "calls an external"),
    ] {
        if g.edges.iter().any(|e| e.kind == kind || (kind == "writes" && e.kind == "reads")) {
            key.push((k, what));
        }
    }
    s.legend(&key);
    s
}

fn svg_layers(g: &Graph) -> Svg {
    let (bw, bh, gap) = (560.0, 44.0, 14.0);
    let up: Vec<&Edge> = g.edges.iter().filter(|e| e.mark == Mark::Bad).take(5).collect();
    // Each upward arc is labelled with what it stands for, so the margin fits the labels.
    let label = |e: &Edge| if e.weight == 1 { trunc(&e.label, 70) } else { format!("{} dependencies", e.weight) };
    let widest = up.iter().map(|e| label(e).chars().count()).max().unwrap_or(0) as f64;
    let x0 = (60.0 + widest * 5.9).max(120.0);
    let mut s = Svg::new();
    let idx: BTreeMap<&str, usize> = g.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let yc = |i: usize| 20.0 + i as f64 * (bh + gap) + bh / 2.0;
    let maxw = up.iter().map(|e| e.weight).max().unwrap_or(1) as f64;
    for (k, e) in up.iter().enumerate() {
        let (Some(&a), Some(&b)) = (idx.get(e.from.as_str()), idx.get(e.to.as_str())) else { continue };
        let reach = 30.0 + k as f64 * 18.0;
        let (y1, y2) = (yc(a), yc(b));
        let d = format!(
            "M{x0:.1},{y1:.1} C{:.1},{y1:.1} {:.1},{y2:.1} {x0:.1},{y2:.1}",
            x0 - reach * 1.6,
            x0 - reach * 1.6
        );
        let width = 1.5 + 2.5 * (e.weight as f64 / maxw);
        let _ = write!(s.body, "<path class=\"a-e bad\" style=\"stroke-width:{width:.1}\" d=\"{d}\" marker-end=\"url(#arb)\"><title>{} → {}: {}</title></path>", esc(&e.from), esc(&e.to), esc(&e.label));
        s.text(x0 - reach * 1.25 - 6.0, (y1 + y2) / 2.0 + 4.0 + k as f64 * 12.0, "a-s a-bad a-halo", "end", &label(e));
    }
    for (i, n) in g.nodes.iter().enumerate() {
        let y = yc(i) - bh / 2.0;
        s.rect(x0, y, bw, bh, "a-band", 8.0, None);
        s.text(x0 + 14.0, y + 19.0, "a-h", "start", &format!("{}. {}", i + 1, n.label));
        if let Some(note) = &n.note {
            s.text(x0 + 14.0, y + 35.0, "a-s", "start", &trunc(note, 92));
        }
    }
    let down: Vec<&Edge> = g.edges.iter().filter(|e| e.mark != Mark::Bad).collect();
    let bottom = yc(g.nodes.len().saturating_sub(1)) + bh / 2.0;
    s.w = x0 + bw + 20.0;
    if !down.is_empty() {
        let n: u32 = down.iter().map(|e| e.weight).sum();
        s.path(
            &format!("M{:.1},{:.1} L{:.1},{:.1}", x0 + bw + 24.0, 24.0, x0 + bw + 24.0, bottom - 4.0),
            "a-e",
            true,
            None,
        );
        s.text(x0 + bw + 34.0, (24.0 + bottom) / 2.0, "a-s", "start", &format!("{n} down"));
        s.w += 80.0;
    }
    s.h = bottom + 10.0;
    let mut key = Vec::new();
    if !up.is_empty() {
        key.push(("bad", "depends on a layer above: against the layers rule"));
    }
    if !down.is_empty() {
        key.push(("line", "depends on layers below"));
    }
    s.legend(&key);
    s
}

fn svg_matrix(g: &Graph) -> Svg {
    let n = g.nodes.len();
    let (left, top, c) = (140.0, 120.0, if n > 40 { 10.0 } else { 15.0 });
    let mut s = Svg::new();
    s.w = left + n as f64 * c + 20.0;
    s.h = top + n as f64 * c + 20.0;
    let idx: BTreeMap<&str, usize> = g.nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    for (i, nd) in g.nodes.iter().enumerate() {
        s.text(left - 6.0, top + i as f64 * c + c * 0.75, "a-s", "end", &trunc(&nd.label, 18));
        let _ = write!(
            s.body,
            "<text class=\"a-s\" transform=\"translate({:.1},{:.1}) rotate(-60)\">{}</text>",
            left + i as f64 * c + c * 0.7,
            top - 6.0,
            esc(&trunc(&nd.label, 18))
        );
        s.rect(left + i as f64 * c, top + i as f64 * c, c - 1.0, c - 1.0, "a-diag", 1.0, None);
    }
    let max = g.edges.iter().map(|e| e.weight).max().unwrap_or(1) as f64;
    for e in &g.edges {
        let (Some(&a), Some(&b)) = (idx.get(e.from.as_str()), idx.get(e.to.as_str())) else { continue };
        let op = 0.25 + 0.75 * ((e.weight as f64).ln_1p() / max.ln_1p().max(1e-9));
        let class = if e.mark == Mark::Bad { "a-c bad" } else { "a-c" };
        let _ = write!(
            s.body,
            "<rect class=\"{class}\" x=\"{:.1}\" y=\"{:.1}\" width=\"{:.1}\" height=\"{:.1}\" style=\"opacity:{op:.2}\"><title>{} → {}: {}</title></rect>",
            left + b as f64 * c,
            top + a as f64 * c,
            c - 1.0,
            c - 1.0,
            esc(&e.from),
            esc(&e.to),
            e.weight
        );
    }
    // A box around each layer's block on the diagonal.
    let mut k = 0;
    for gr in &g.groups {
        let m = g.nodes.iter().filter(|n| n.group.as_deref() == Some(gr.as_str())).count();
        if m > 0 {
            s.rect(
                left + k as f64 * c - 0.5,
                top + k as f64 * c - 0.5,
                m as f64 * c,
                m as f64 * c,
                "a-g",
                0.0,
                Some(gr),
            );
            k += m;
        }
    }
    s
}

/// A sitemap: each view once, under the first view that links to it (breadth first from the
/// entries), with the other views that link to it alongside.
struct Sitemap<'a> {
    /// (view, depth, other views linking to it)
    rows: Vec<(String, usize, Vec<String>)>,
    parent: BTreeMap<&'a str, &'a str>,
    lost: Vec<String>,
}

fn sitemap(g: &Graph) -> Sitemap<'_> {
    let roots: Vec<&str> = g.nodes.iter().filter(|n| n.kind == "entry").map(|n| n.id.as_str()).collect();
    let edges: Vec<(&str, &str)> = g
        .edges
        .iter()
        .filter(|e| g.nodes.iter().any(|n| n.id == e.to))
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect();
    let mut depth = BTreeMap::new();
    crate::contract_map::first_ways(&mut depth, &roots, &edges);
    let parent: BTreeMap<&str, &str> =
        depth.iter().filter_map(|(id, (_, way))| Some((*id, edges[(*way)?].0))).collect();
    // Depth first over the tree, children in link order.
    let mut rows = Vec::new();
    fn walk<'a>(
        g: &'a Graph,
        at: &'a str,
        d: usize,
        parent: &BTreeMap<&'a str, &'a str>,
        rows: &mut Vec<(String, usize, Vec<String>)>,
    ) {
        let mut also: Vec<String> = Vec::new();
        for e in g.edges.iter().filter(|e| e.to == at && parent.get(at) != Some(&e.from.as_str())) {
            if !also.contains(&e.from) {
                also.push(e.from.clone());
            }
        }
        rows.push((at.to_string(), d, also));
        let mut seen: Vec<&str> = Vec::new();
        for e in g.edges.iter().filter(|e| e.from == at && parent.get(e.to.as_str()) == Some(&at)) {
            if !seen.contains(&e.to.as_str()) {
                seen.push(&e.to);
                walk(g, &e.to, d + 1, parent, rows);
            }
        }
    }
    for n in g.nodes.iter().filter(|n| n.kind == "entry") {
        walk(g, &n.id, 0, &parent, &mut rows);
    }
    let lost = g.nodes.iter().filter(|n| !depth.contains_key(n.id.as_str())).map(|n| n.id.clone()).collect();
    Sitemap { rows, parent, lost }
}

fn svg_navigation(g: &Graph) -> Svg {
    let site = sitemap(g);
    let (indent, rh, bw, bh) = (30.0, 42.0, 236.0, 32.0);
    let mut s = Svg::new();
    let mut boxes = String::new();
    let mut y = 10.0;
    let mut at: BTreeMap<String, (f64, f64)> = BTreeMap::new();
    let mut lines = String::new();
    let mut stubs = String::new();
    let link_bad = |from: &str, to: &str| g.edges.iter().any(|e| e.from == from && e.to == to && e.mark == Mark::Bad);
    let mut widest: f64 = 0.0;
    let draw = |boxes: &mut String, n: &Node, x: f64, y: f64, bad: bool, dashed: bool| {
        let class = format!(
            "a-node{}{}{}",
            if bad { " bad" } else { "" },
            if n.kind == "entry" { " initial" } else { "" },
            if dashed { " dashed" } else { "" }
        );
        let _ = write!(boxes, "<rect class=\"{class}\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"{bw}\" height=\"{bh}\" rx=\"6\"{}><title>{}: {}</title></rect>", if dashed { " stroke-dasharray=\"4 3\"" } else { "" }, esc(&n.id), esc(n.note.as_deref().unwrap_or("")));
        text_el(boxes, x + 9.0, y + 14.0, "a-t", "start", &trunc(&n.label, 30));
        // Mostly capitals: about 7px a character at this size.
        text_el(
            boxes,
            x + 9.0,
            y + 26.0,
            "a-s",
            "start",
            &trunc(n.note.as_deref().unwrap_or(""), ((bw - 18.0) / 7.0) as usize),
        );
    };
    for (id, depth, also) in &site.rows {
        let n = g.nodes.iter().find(|n| n.id == *id).unwrap();
        let x = 12.0 + *depth as f64 * indent;
        let parent = site.parent.get(id.as_str()).copied();
        let bad_in = parent.is_some_and(|p| link_bad(p, id));
        if let Some((px, py)) = parent.and_then(|p| at.get(p)).copied() {
            // The parent's trunk down to this row, then a stub into the box: only the stub of a
            // reported link is red, so the trunk doesn't colour its siblings.
            let lx = px + 12.0;
            let _ = write!(lines, "<path class=\"a-e\" d=\"M{lx:.1},{:.1} L{lx:.1},{:.1}\"/>", py + bh, y + bh / 2.0);
            let class = if bad_in { "a-e bad" } else { "a-e" };
            let _ = write!(
                stubs,
                "<path class=\"{class}\" d=\"M{lx:.1},{:.1} L{:.1},{:.1}\" marker-end=\"url(#{})\"/>",
                y + bh / 2.0,
                x,
                y + bh / 2.0,
                if bad_in { "arb" } else { "ar" }
            );
        }
        draw(&mut boxes, n, x, y, bad_in || n.mark == Mark::Bad, false);
        // Beside the box: the links that open it from its parent, then other views linking here.
        let mut side: Vec<(String, bool)> = Vec::new();
        if let Some(p) = parent {
            let ls: Vec<&Edge> = g.edges.iter().filter(|e| e.from == p && e.to == *id).collect();
            if ls.len() > 1 || ls.iter().any(|e| e.mark == Mark::Bad) {
                side.push((
                    format!(
                        "via {}",
                        ls.iter()
                            .map(|e| format!("{}(){}", e.label, if e.mark == Mark::Bad { " ✗" } else { "" }))
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    ls.iter().any(|e| e.mark == Mark::Bad),
                ));
            }
        }
        if !also.is_empty() {
            side.push((format!("also from {}", also.join(", ")), also.iter().any(|f| link_bad(f, id))));
        }
        let mut sx = x + bw + 10.0;
        for (t, bad) in &side {
            text_el(&mut boxes, sx, y + 20.0, if *bad { "a-s a-bad" } else { "a-s" }, "start", t);
            sx += t.chars().count() as f64 * 5.9 + 16.0;
        }
        widest = widest.max(sx);
        widest = widest.max(x + bw + 12.0);
        at.insert(id.clone(), (x, y));
        y += rh;
    }
    if !site.lost.is_empty() {
        y += 14.0;
        text_el(&mut boxes, 12.0, y + 4.0, "a-h", "start", "Not reachable: no link leads here");
        y += 14.0;
        for id in &site.lost {
            let n = g.nodes.iter().find(|n| n.id == *id).unwrap();
            draw(&mut boxes, n, 12.0, y, n.mark == Mark::Bad, true);
            y += rh;
        }
    }
    s.body.push_str(&lines);
    s.body.push_str(&stubs);
    s.body.push_str(&boxes);
    s.w = widest.max(420.0);
    s.h = y + 4.0;
    let mut key = vec![("thick", "a way in (@entry)"), ("line", "opens")];
    if g.edges.iter().any(|e| e.mark == Mark::Bad) || g.nodes.iter().any(|n| n.mark == Mark::Bad) {
        key.push(("bad", "a link the checks report"));
    }
    s.legend(&key);
    s
}

fn svg_columns(g: &Graph, groups: &[&str], widths: &[f64]) -> Svg {
    let (rh, gap) = (40.0, 90.0);
    let mut s = Svg::new();
    let mut pos: BTreeMap<&str, (f64, f64, f64, f64)> = BTreeMap::new();
    let mut x = 10.0;
    let mut tall: f64 = 0.0;
    let mut boxes = String::new();
    for (gi, gr) in groups.iter().enumerate() {
        let w = widths[gi];
        s.text(x, 18.0, "a-h", "start", gr);
        let ns: Vec<&Node> = g.nodes.iter().filter(|n| n.group.as_deref() == Some(*gr)).collect();
        for (i, n) in ns.iter().enumerate() {
            let y = 28.0 + i as f64 * rh;
            // Name, and under it who may open the view or what the API needs.
            let bh = if n.note.is_some() { 34.0 } else { 22.0 };
            pos.insert(&n.id, (x, y, w, bh));
            let class = if n.mark == Mark::Bad { "a-node bad" } else { "a-node" };
            let full = format!("{}{}", n.id, n.note.as_ref().map(|t| format!(": {t}")).unwrap_or_default());
            let _ = write!(boxes, "<rect class=\"{class}\" x=\"{x:.1}\" y=\"{y:.1}\" width=\"{w}\" height=\"{bh}\" rx=\"5\"><title>{}</title></rect><text class=\"a-t\" x=\"{:.1}\" y=\"{:.1}\">{}</text>", esc(&full), x + 8.0, y + 15.0, esc(&trunc(&n.label, ((w - 16.0) / 8.2) as usize)));
            if let Some(t) = &n.note {
                // Mostly capitals: about 7px a character at this size.
                let _ = write!(
                    boxes,
                    "<text class=\"a-s\" x=\"{:.1}\" y=\"{:.1}\">{}</text>",
                    x + 8.0,
                    y + 28.0,
                    esc(&trunc(t, ((w - 16.0) / 7.0) as usize))
                );
            }
            tall = tall.max(y + rh);
        }
        x += w + gap;
    }
    s.w = x - gap + 10.0;
    s.h = tall + 6.0;
    for e in &g.edges {
        if e.kind == "opens" {
            continue; // the view's own gate is written under its name
        }
        let (Some(&(x1, y1, w1, h1)), Some(&(x2, y2, _, h2))) = (pos.get(e.from.as_str()), pos.get(e.to.as_str()))
        else {
            continue;
        };
        let (sx, sy, tx, ty) = (x1 + w1, y1 + h1 / 2.0, x2, y2 + h2 / 2.0);
        let mid = (sx + tx) / 2.0;
        let class = if e.mark == Mark::Bad { "a-e bad" } else { "a-e faint" };
        s.path(
            &format!("M{sx:.1},{sy:.1} C{mid:.1},{sy:.1} {mid:.1},{ty:.1} {tx:.1},{ty:.1}"),
            class,
            true,
            Some(&format!("{} → {} ({})", e.from, e.to, e.label)),
        );
    }
    s.body.push_str(&boxes);
    let mut key = vec![("faint", "view offers or calls the API; API needs the permission")];
    if g.edges.iter().any(|e| e.mark == Mark::Bad) {
        key.push(("bad", "offered without the permission it needs (L006)"));
    }
    s.legend(&key);
    s
}

// ---------------------------------------------------------------- HTML

/// Escaped text with `code` spans shown as code.
fn rich(s: &str) -> String {
    let mut o = String::new();
    for (i, part) in esc(s).split('`').enumerate() {
        if i % 2 == 1 {
            let _ = write!(o, "<code>{part}</code>");
        } else {
            o.push_str(part);
        }
    }
    o
}

fn table_html(t: &Table, grid: bool) -> String {
    let mut o = String::from("<div class=\"tw\"><table><thead><tr>");
    for (i, h) in t.head.iter().enumerate() {
        let _ = write!(o, "<th{}>{}</th>", if grid && i >= 2 { " class=\"c\"" } else { "" }, esc(h));
    }
    o.push_str("</tr></thead><tbody>");
    for r in &t.rows {
        o.push_str("<tr>");
        for (i, c) in r.iter().enumerate() {
            let mut class = Vec::new();
            if grid && i >= 2 {
                class.push("c");
            }
            match c.mark {
                Mark::Bad => class.push("bad"),
                Mark::Good => class.push("good"),
                Mark::Plain => {}
            }
            if !grid && i == 0 {
                class.push("name");
            }
            if c.text.contains('\n') {
                class.push("lines");
            }
            let mut body =
                if grid && i < 2 { format!("<code>{}</code>", esc(&c.text.replace('`', ""))) } else { rich(&c.text) };
            if let Some(n) = &c.note {
                let _ = write!(body, "<span class=\"n\">{}</span>", rich(n));
            }
            let _ = write!(
                o,
                "<td{}>{body}</td>",
                if class.is_empty() { String::new() } else { format!(" class=\"{}\"", class.join(" ")) }
            );
        }
        o.push_str("</tr>");
    }
    // The key is said once per section, not under every table.
    o.push_str("</tbody></table></div>");
    o
}

/// One page, each fact once: the findings first, then the interfaces, the components, the
/// lifecycles (one key for all), the layers and the screens.
pub fn html(title: &str, intro: &str, maps: &[ContractMap], flows: &[Flow], gs: &[Graph]) -> String {
    let mut o = String::new();
    let _ = write!(
        o,
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{}</title><style>{TOKENS}{STYLE}
body{{margin:0;background:var(--page);color:var(--ink);font:15px/1.5 ui-sans-serif,system-ui,-apple-system,sans-serif}}
main{{max-width:1180px;margin:0 auto;padding:24px 16px 64px}}h1{{font-size:26px;margin:0 0 4px}}h2{{font-size:20px;margin:0 0 4px}}h3{{font-size:16px;margin:22px 0 2px}}
.muted{{color:var(--muted)}}section{{background:var(--surface);border:1px solid var(--band);border-radius:12px;padding:18px;margin:22px 0}}
.fig{{overflow-x:auto;margin:10px 0}}.fig svg{{max-width:none;height:auto}}pre{{background:var(--band);border-radius:8px;padding:10px 12px;overflow-x:auto;font:12.5px/1.45 ui-monospace,SFMono-Regular,Menlo,monospace;margin:8px 0}}
ul.f{{padding-left:18px;margin:8px 0}}ul.f li{{padding:3px 0}}ul.f a{{color:var(--accent);font-size:13px}}details summary{{cursor:pointer;color:var(--muted);font-size:13px}}
p code,li code,td code{{font:12.5px ui-monospace,Menlo,monospace;background:var(--band);border-radius:4px;padding:0 3px}}
nav{{position:sticky;top:0;background:var(--page);padding:8px 0;z-index:1}}nav a{{color:var(--accent);margin-right:14px;font-size:14px;text-decoration:none}}
.tw{{overflow-x:auto;margin:10px 0}}table{{border-collapse:collapse;font-size:13px}}th,td{{border-bottom:1px solid var(--band);padding:5px 10px 5px 0;text-align:left;vertical-align:top}}
th{{color:var(--muted);font-weight:600;white-space:nowrap}}td.c,th.c{{text-align:center;padding:5px 6px}}td.bad{{color:var(--bad);font-weight:600}}td.good{{color:var(--good)}}
td .n{{display:block;color:var(--muted);font-size:12px;font-weight:400;white-space:normal;min-width:220px;max-width:300px}}td.name{{font-weight:600}}td.lines{{white-space:pre-line}}
.key{{font-size:13px;color:var(--muted);margin:6px 0}}.bad{{color:var(--bad)}}
</style></head><body><main><h1>{}</h1><p class=\"muted\">{}</p>",
        esc(title),
        esc(title),
        rich(intro)
    );
    let of = |v: &str| gs.iter().filter(|g| g.view == v).collect::<Vec<_>>();
    // (anchor, nav label, graphs)
    let parts: Vec<(&str, &str, Vec<&Graph>)> = [
        ("navigation", "Navigation", of("navigation")),
        ("screens", "Screens", of("screens")),
        ("forms", "Forms", of("forms")),
        ("lifecycles", "Lifecycles", of("machines")),
        ("interfaces", "Interfaces", of("interfaces")),
        ("components", "Components", of("structure")),
        ("layers", "Layers", of("layers")),
        ("matrix", "Matrix", of("matrix")),
    ]
    .into_iter()
    .filter(|p| !p.2.is_empty())
    .collect();
    // Findings: every ✗ once, pointing at the part that shows it.
    let mut findings: Vec<(String, &str, &str)> = Vec::new();
    for m in maps {
        for f in &m.findings {
            findings.push((f.clone(), "contracts", "Contracts"));
        }
    }
    // The maps and the lifecycles say the same.
    if maps.is_empty() && of("machines").is_empty() {
        findings.extend(flows.iter().flat_map(Flow::findings).map(|x| (x, "flows", "Flows")));
    }
    for (anchor, label, list) in &parts {
        for g in list {
            for f in g.findings.iter().filter(|f| f.starts_with('✗')) {
                if !findings.iter().any(|(x, _, _)| x == f) {
                    findings.push((f.clone(), anchor, label));
                }
            }
        }
    }
    o.push_str("<nav><a href=\"#findings\">Findings</a>");
    if !maps.is_empty() {
        o.push_str("<a href=\"#contracts\">Contracts</a>");
    }
    if !flows.is_empty() {
        o.push_str("<a href=\"#flows\">Flows</a>");
    }
    for (anchor, label, _) in &parts {
        let _ = write!(o, "<a href=\"#{anchor}\">{label}</a>");
    }
    o.push_str("</nav>");
    let _ = write!(o, "<section id=\"findings\"><h2>Findings</h2>");
    if findings.is_empty() {
        o.push_str("<p class=\"muted\">The checks found nothing.</p>");
    } else {
        let _ = write!(
            o,
            "<p class=\"muted\">{} things the checks report. Each is marked in red where it shows.</p><ul class=\"f\">",
            findings.len()
        );
        for (f, anchor, label) in &findings {
            let _ = write!(
                o,
                "<li><span class=\"bad\">{}</span> <a href=\"#{anchor}\">{label}</a></li>",
                rich(f.trim_start_matches('✗').trim())
            );
        }
        o.push_str("</ul>");
    }
    o.push_str("</section>");
    if !maps.is_empty() {
        o.push_str("<section id=\"contracts\"><h2>Contracts</h2><p class=\"muted\">Each package as its contracts: who calls one, who provides it, what that touches, and what's promised.</p>");
        for m in maps {
            let _ = write!(o, "<h3>{}</h3><div class=\"fig\">{}</div>", esc(m.title()), contract_map::svg(m, false));
            o.push_str(&contract_map::tables_html(m));
        }
        o.push_str("</section>");
    }
    if !flows.is_empty() {
        o.push_str("<section id=\"flows\"><h2>Flows</h2><p class=\"muted\">What happens to one thing as people use the screens: each screen with the statuses it's shown in, and what moves it from one to the next. A dashed line with a ? is something the spec doesn't say.</p>");
        for f in flows {
            let _ = write!(o, "<h3>{}</h3><div class=\"fig\">{}</div>", esc(&f.title), flow::svg(f, false));
        }
        o.push_str("</section>");
    }
    for (anchor, label, list) in &parts {
        let _ = write!(o, "<section id=\"{anchor}\">");
        match *anchor {
            "lifecycles" => {
                let _ = write!(
                    o,
                    "<h2>{label}</h2><p class=\"muted\">Each state machine, and which screen actions are offered in each state. A red state offers something its operation refuses there.</p><p class=\"key\">In the drawings: a filled dot leads into where a record starts (no way in), and where it ends (no way out) leads to a ringed dot, as in UML; a dashed arrow goes back, and a <span class=\"bad\">red</span> state offers an action that's refused there.<br>In the grids: ✓ offered and allowed · <span class=\"bad\">✗ offered, but the operation refuses it</span> · ○ allowed, but the screen doesn't offer it.</p>"
                );
                for g in list {
                    let _ = write!(o, "<h3>{}</h3>", esc(&g.title));
                    // States without transitions are just a row of boxes: the grid says it all.
                    if !g.edges.is_empty() {
                        let _ = write!(o, "<div class=\"fig\">{}</div>", svg_with(g, false, false));
                    } else {
                        let _ = write!(
                            o,
                            "<p class=\"muted\">{}</p>",
                            rich(g.caption.split(" Under each state").next().unwrap_or(""))
                        );
                    }
                    if let Some(t) = &g.table {
                        o.push_str(&table_html(t, true));
                    }
                    if !g.source.is_empty() {
                        let _ = write!(
                            o,
                            "<details><summary>From the spec</summary><pre>{}</pre></details>",
                            esc(&g.source)
                        );
                    }
                }
            }
            _ => {
                for g in list {
                    let _ = write!(o, "<h2>{}</h2><p class=\"muted\">{}</p>", esc(&g.title), rich(&g.caption));
                    // The screens are clearer as their table than as 34 rows of lines.
                    if !g.nodes.is_empty() && g.view != "screens" {
                        let _ = write!(o, "<div class=\"fig\">{}</div>", svg_with(g, false, true));
                    }
                    if let Some(t) = &g.table {
                        o.push_str(&table_html(t, false));
                    }
                    if !g.source.is_empty() {
                        let _ = write!(
                            o,
                            "<details><summary>From the spec</summary><pre>{}</pre></details>",
                            esc(&g.source)
                        );
                    }
                }
            }
        }
        o.push_str("</section>");
    }
    o.push_str("</main></body></html>\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_graph() -> Graph {
        Graph {
            view: "structure",
            name: "demo".into(),
            title: "Line 1\nLine \"2\" & <tag> \\ path".into(),
            source: String::new(),
            groups: vec!["Group \"A\"\nSub".into()],
            nodes: vec![
                Node {
                    id: "node\"1".into(),
                    label: "A & B \"quoted\" \\ dir".into(),
                    kind: "component",
                    group: Some("Group \"A\"\nSub".into()),
                    mark: Mark::Plain,
                    note: Some("line1\nline2".into()),
                },
                Node {
                    id: "node2".into(),
                    label: "Target".into(),
                    kind: "store",
                    group: None,
                    mark: Mark::Plain,
                    note: None,
                },
            ],
            edges: vec![Edge {
                from: "node\"1".into(),
                to: "node2".into(),
                label: "a & \"b\"\nc\\d".into(),
                kind: "writes",
                mark: Mark::Plain,
                weight: 1,
            }],
            findings: Vec::new(),
            caption: String::new(),
            table: None,
        }
    }

    #[test]
    fn trunc_handles_small_limits_without_underflow() {
        assert_eq!(trunc("hello", 0), "");
        assert_eq!(trunc("", 0), "");
        assert_eq!(trunc("hello", 1), "…");
        assert_eq!(trunc("a", 1), "a");
        assert_eq!(trunc("hi", 2), "hi");
        assert_eq!(trunc("hello", 2), "h…");
        assert_eq!(trunc("hello", 4), "hel…");
        assert_eq!(trunc("héllo", 3), "hé…");
    }

    #[test]
    fn dot_escapes_graphviz_strings_not_html() {
        let out = dot(&sample_graph());
        assert!(!out.contains("&amp;"), "DOT should not HTML-escape &: {out}");
        assert!(!out.contains("&quot;"), "DOT should not HTML-escape \": {out}");
        assert!(!out.contains("&lt;"), "DOT should not HTML-escape <: {out}");
        assert!(out.contains(r#"label="Line 1\nLine \"2\" & <tag> \\ path""#), "{out}");
        assert!(out.contains(r#"subgraph cluster_0 { label="Group \"A\"\nSub";"#), "{out}");
        assert!(out.contains(r#""node\"1" [label="A & B \"quoted\" \\ dir\nline1\nline2"];"#), "{out}");
        assert!(out.contains(r#"label="a & \"b\"\nc\\d""#), "{out}");
    }

    #[test]
    fn mermaid_escapes_title_comments_and_subgraph_labels() {
        let out = mermaid(&sample_graph());
        let comment_line = out.lines().nth(1).expect("comment line");
        assert_eq!(comment_line, r#"  %% Line 1 Line "2" & <tag> \ path"#);
        assert!(out.contains("  subgraph g_Group__A__Sub[\"Group 'A'<br/>Sub\"]"), "{out}");
        assert!(out.contains("node_1[\"A & B 'quoted' \\ dir<br/>line1<br/>line2\"]"), "{out}");
        assert!(out.contains("|\"a & 'b'<br/>c\\d\"|"), "{out}");
    }
}
