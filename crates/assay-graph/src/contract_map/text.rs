//! Text and JSON formatting for the contract map.

use super::model::{
    kind_text, note_lines, CKind, CNode, ContractMap, LinkKind, Promise, PromiseTable, QUIET, UNREACHED,
};
use crate::graph::Mark;
use crate::render::trunc;
use std::fmt::Write;

/// The order things are read in: by column, then as declared. Views come as their tree, and
/// those not reached last.
fn reading_order(m: &ContractMap) -> Vec<&CNode> {
    let mut v: Vec<&CNode> = m.nodes.iter().filter(|n| n.depth.is_none() && !n.unreached()).collect();
    v.sort_by_key(|n| (n.col, n.order));
    let tree = m.tree();
    if let Some(first) = tree.first() {
        let at = v.iter().position(|n| n.col > first.col).unwrap_or(v.len());
        v.splice(at..at, tree);
    }
    v.extend(m.unreached());
    v
}

/// The map as text: each thing with what it calls, writes and promises, then the promise
/// tables of the contracts and the notes.
pub fn text(m: &ContractMap) -> String {
    let mut out = format!("{}\n", m.title());
    if m.is_empty() {
        out.push_str("\nNothing to draw: no contracts, components, views or stores.\n");
    }
    let lined = m.lined_promises();
    let names = |ids: &[usize]| ids.iter().map(|i| m.promises[*i].name.as_str()).collect::<Vec<_>>().join(", ");
    let arrows = |out: &mut String, n: &CNode, row: Option<&str>, pad: &str| {
        for l in m.links.iter().filter(|l| l.from == n.id && l.from_row.as_deref() == row) {
            let to = m.target(l);
            let bad = if l.mark == Mark::Bad { "✗ " } else { "" };
            // A line that stands for several things says which.
            let what = l.detail.as_ref().unwrap_or(&l.label);
            let _ = match l.kind {
                LinkKind::Calls if l.detail.is_some() => writeln!(out, "{pad}{bad}→ calls {to}: {what}"),
                LinkKind::Calls => writeln!(out, "{pad}{bad}→ calls {to}"),
                LinkKind::Writes | LinkKind::Reads => {
                    let verb = if l.kind == LinkKind::Writes { "writes" } else { "reads" };
                    let store = m.called(&l.to, None);
                    if l.label.is_empty() {
                        writeln!(out, "{pad}{bad}→ {verb} {store}")
                    } else {
                        writeln!(out, "{pad}{bad}→ {verb} {store}: {what}")
                    }
                }
                LinkKind::Opens => writeln!(out, "{pad}→ opens {to}"),
                LinkKind::Provides if l.label.is_empty() => writeln!(out, "{pad}→ also provides {to}"),
                LinkKind::Provides => writeln!(out, "{pad}{bad}→ provides {what}, which {to} declares"),
                LinkKind::Via => writeln!(out, "{pad}⋯ {to} only via {what} ({})", l.label),
                LinkKind::Never => writeln!(out, "{pad}✕ never {to} ({})", l.label),
                // Told with the contract, or under the node.
                LinkKind::Check => Ok(()),
            };
        }
    };
    let bad = |k: Mark| if k == Mark::Bad { "✗ " } else { "" };
    let order = reading_order(m);
    let lost: Vec<&str> = m.unreached().map(|n| n.label.as_str()).collect();
    let mut told = false;
    for n in order.iter().filter(|n| n.inside.is_none() && !n.quiet) {
        if n.unreached() && !told {
            let _ = writeln!(out, "\n{UNREACHED}: {}", lost.join(", "));
            told = true;
        }
        let start = out.len();
        let providers: Vec<&&CNode> = order.iter().filter(|p| p.inside.as_deref() == Some(&n.id)).collect();
        out.push('\n');
        let kind = kind_text(n);
        let _ = writeln!(
            out,
            "{}{}{}",
            bad(n.mark),
            n.label,
            if kind.is_empty() { String::new() } else { format!("   {kind}") }
        );
        for l in note_lines(n) {
            let _ =
                writeln!(out, "  {}{l}", if n.kind == CKind::Component && !l.starts_with('@') { "param " } else { "" });
        }
        if let Some(a) = &n.opened_by {
            let _ = writeln!(out, "  opened by: {}", m.called(&a.node, a.row.as_deref()));
        }
        // A contract in its package's box: what it asks for, and what's called of it.
        if n.kind == CKind::Package && !n.rows.is_empty() {
            for r in &n.rows {
                let asks = r.detail.as_ref().map(|d| format!(" {d}")).unwrap_or_default();
                let ops = if r.ops.is_empty() { String::new() } else { format!(": {}", r.ops.join("; ")) };
                let _ = writeln!(out, "  {}{}{asks}{ops}", bad(r.mark), r.text);
            }
            arrows(&mut out, n, None, "  ");
            continue;
        }
        let wide = n.rows.iter().map(|r| r.text.chars().count()).max().unwrap_or(0);
        for r in &n.rows {
            let mut line = format!("  {}{}", bad(r.mark), r.text);
            if let Some(g) = &r.gives {
                let _ = write!(line, " returns {g}");
            }
            if n.kind == CKind::Store {
                let chips: Vec<String> = m
                    .chips_with(&lined, &n.id, Some(&r.id))
                    .iter()
                    .map(|i| format!("[{}]", m.promises[*i].name))
                    .collect();
                let rest: Vec<String> =
                    [r.machine.join("; "), chips.join(" "), m.written(n, r, true).unwrap_or_default()]
                        .into_iter()
                        .filter(|s| !s.is_empty())
                        .collect();
                if !rest.is_empty() {
                    line = format!("  {}{:wide$}   {}", bad(r.mark), r.text, rest.join("   "));
                }
            } else if let (CKind::View, Some(g)) = (n.kind, &r.detail) {
                let _ = write!(line, " [{g}]");
            }
            let _ = writeln!(out, "{line}");
            arrows(&mut out, n, Some(&r.id), "    ");
        }
        if !providers.is_empty() {
            let list: Vec<String> = providers
                .iter()
                .map(|p| {
                    let mut inner = p.note.clone();
                    inner.extend(p.package.iter().map(|x| format!("from {x}")));
                    if inner.is_empty() {
                        p.label.clone()
                    } else {
                        format!("{} ({})", p.label, inner.join("; "))
                    }
                })
                .collect();
            let _ = writeln!(out, "  provided by: {}", list.join(", "));
        }
        // A contract's promises are in its table below.
        if providers.is_empty() {
            let chips = m.chips_with(&lined, &n.id, None);
            if !chips.is_empty() {
                let _ = writeln!(out, "  promises: {}", names(&chips));
            }
        }
        arrows(&mut out, n, None, "  ");
        let within = |id: &str| id == n.id || providers.iter().any(|p| p.id == id);
        for l in m.links.iter().filter(|l| l.kind == LinkKind::Check && within(&l.from)) {
            let name = &l.label;
            let (a, b) = (m.called(&l.from, l.from_row.as_deref()), m.called(&l.to, l.to_row.as_deref()));
            let _ = if l.from_row.is_some() {
                writeln!(out, "  ⋯ {name}: {a} — {b}")
            } else {
                writeln!(
                    out,
                    "  ⋯ {a} checked against {b}: {name}{}",
                    l.detail.as_ref().map(|d| format!(", {d}")).unwrap_or_default()
                )
            };
        }
        for p in providers {
            let mut body = String::new();
            for r in &p.rows {
                let _ = writeln!(body, "  {}{}", bad(r.mark), r.text);
                arrows(&mut body, p, Some(&r.id), "    ");
            }
            arrows(&mut body, p, None, "  ");
            if !body.is_empty() {
                let _ = write!(out, "{}{}\n{body}", bad(p.mark), p.label);
            }
        }
        // As deep as the view is, after the blank line before it.
        if let Some(d) = n.depth.or(n.unreached().then_some(1)).filter(|d| *d > 0) {
            let pad = "  ".repeat(d);
            let told: Vec<String> =
                out[start..].lines().map(|l| if l.is_empty() { String::new() } else { format!("{pad}{l}") }).collect();
            out.truncate(start);
            out.push_str(&told.join("\n"));
            out.push('\n');
        }
    }
    let quiet: Vec<&str> = m.nodes.iter().filter(|n| n.quiet).map(|n| n.label.as_str()).collect();
    if !quiet.is_empty() {
        let _ = writeln!(out, "\n{QUIET}: {}", quiet.join(", "));
    }
    for t in m.tables.iter().filter(|t| !t.providers.is_empty()) {
        out.push('\n');
        out.push_str(&table_text(m, t));
    }
    if !m.notes.is_empty() {
        out.push_str("\nNotes\n");
        for n in &m.notes {
            let _ = writeln!(
                out,
                "  {}{} {}",
                bad(n.mark),
                if matches!(n.kind, "open" | "free" | "skip") { format!("{}:", n.kind) } else { n.kind.to_string() },
                n.text
            );
        }
    }
    if !m.findings.is_empty() {
        out.push('\n');
        for f in &m.findings {
            let _ = writeln!(out, "{f}");
        }
    }
    out
}

fn table_text(m: &ContractMap, t: &PromiseTable) -> String {
    let what = |p: &Promise| match &p.under {
        Some(u) => format!("{}  (under {u})", p.name),
        None => p.name.clone(),
    };
    let heads: Vec<String> = t.providers.iter().map(|p| m.called(p, None)).collect();
    let first = t
        .rows
        .iter()
        .map(|i| what(&m.promises[*i]).chars().count() + 4)
        .chain([t.title.chars().count()])
        .max()
        .unwrap_or(0);
    let mut out = format!("{:first$}", t.title);
    for h in &heads {
        let _ = write!(out, "  {h}");
    }
    out.push('\n');
    let mut group: Option<&str> = None;
    for i in &t.rows {
        let p = &m.promises[*i];
        if group != Some(&p.group) {
            let _ = writeln!(out, "  {}", trunc(&p.group, 96));
            group = Some(&p.group);
        }
        let name = what(p);
        let _ = write!(out, "    {name:w$}", w = first - 4);
        for (id, h) in t.providers.iter().zip(&heads) {
            let w = h.chars().count();
            let _ = write!(out, "  {:^w$}", if p.binds.contains(id) { "●" } else { "–" });
        }
        while out.ends_with(' ') {
            out.pop();
        }
        out.push('\n');
    }
    out
}

pub fn json(ms: &[ContractMap]) -> String {
    serde_json::to_string_pretty(ms).unwrap_or_default() + "\n"
}
