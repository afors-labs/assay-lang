//! The system map (reference §17): a whole project in the marks of the contract map. A box is
//! a subsystem, or a package that belongs to none; subsystems are stacked in the order of the
//! `layers(…)` rule. Lines are what the spec says one calls, provides, writes or reads of
//! another, each standing for all of that kind. A line that goes up a layer is red.

use crate::contract_map::*;
use crate::graph::{items, layout, summary, Mark};
use assay_check::analysis::*;
use assay_check::diagnostics::{Diagnostic, Severity};
use assay_syntax::ast::*;
use std::collections::{BTreeMap, BTreeSet};

/// A box: a subsystem by name, or a package.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Debug)]
enum Unit {
    Sub(String),
    Pkg(String),
}

impl Unit {
    fn id(&self) -> String {
        match self {
            Unit::Sub(s) => format!("subsystem {s}"),
            Unit::Pkg(p) => format!("package {p}"),
        }
    }
    fn name(&self) -> &str {
        let (Unit::Sub(s) | Unit::Pkg(s)) = self;
        s
    }
}

/// `3 contracts: A, B, C`, or nothing for none.
fn counted(what: &str, names: &[String]) -> Option<String> {
    (!names.is_empty())
        .then(|| format!("{} {what}{}: {}", names.len(), if names.len() == 1 { "" } else { "s" }, names.join(", ")))
}

/// Whether the project has a system map (at least two subsystems/packages that connect or declare
/// subsystems), checked without constructing the full map or counting promises.
pub fn has_system_map(an: &Analysis) -> bool {
    let lay = layout(an);
    let all = items(an);
    let package = |id: ItemId| an.file(id.file).package.clone();
    let iface = |id: ItemId| if let ItemKind::Iface { kind, .. } = &an.item(id).kind { Some(*kind) } else { None };
    let declared: BTreeSet<&str> = all
        .iter()
        .filter_map(|id| {
            if let ItemKind::Subsystem { name, .. } = &an.item(*id).kind {
                Some(name.text.as_str())
            } else {
                None
            }
        })
        .collect();
    let unit = |id: ItemId| -> Unit {
        let own = (iface(id) == Some(IfaceKind::Component)).then(|| lay.of.get(&named(an, id))).flatten();
        match own.or_else(|| lay.pkg.get(&package(id))) {
            Some(s) if declared.contains(s.as_str()) => Unit::Sub(s.clone()),
            _ => Unit::Pkg(package(id)),
        }
    };
    let outside =
        |id: ItemId| matches!(&an.item(id).kind, ItemKind::Store { .. }) || iface(id) == Some(IfaceKind::External);

    let mut units: BTreeSet<Unit> =
        lay.subsystems.iter().filter(|s| declared.contains(s.as_str())).map(|s| Unit::Sub(s.clone())).collect();
    let inner: Vec<ItemId> = all.iter().copied().filter(|id| iface(*id).is_some() && !outside(*id)).collect();
    for &id in &inner {
        units.insert(unit(id));
    }
    if units.len() < 2 {
        return false;
    }
    if !declared.is_empty() {
        return true;
    }

    let outer = |id: ItemId| format!("{} {}::{}", an.item(id).kind.keyword(), package(id), named(an, id));
    let mut shared_outer: BTreeMap<String, Unit> = BTreeMap::new();
    for id in inner {
        let from = unit(id);
        for t in touches(an, id) {
            if outside(t.to) {
                let target = outer(t.to);
                if let Some(first) = shared_outer.get(&target) {
                    if *first != from {
                        return true;
                    }
                } else {
                    shared_outer.insert(target, from.clone());
                }
            } else if unit(t.to) != from {
                return true;
            }
        }
        let ItemKind::Iface { kind: IfaceKind::Component, members, .. } = &an.item(id).kind else { continue };
        for p in members.iter().filter_map(|m| if let Member::Provides(ps) = m { Some(ps) } else { None }).flatten() {
            let Some(Sym::Item(i)) = an.resolve_path(id.file, p) else { continue };
            if iface(i).is_some() && !outside(i) && unit(i) != from {
                return true;
            }
        }
    }
    false
}

/// The map of every package at once, or none when they don't touch each other: each is then a
/// picture of its own. `diags` are the diagnostics of every file.
pub fn system_map(an: &Analysis, diags: &[(FileId, Diagnostic)]) -> Option<ContractMap> {
    let lay = layout(an);
    let all = items(an);
    let package = |id: ItemId| an.file(id.file).package.clone();
    let iface = |id: ItemId| if let ItemKind::Iface { kind, .. } = &an.item(id).kind { Some(*kind) } else { None };
    let declared: BTreeMap<&str, ItemId> = all
        .iter()
        .filter_map(|id| {
            if let ItemKind::Subsystem { name, .. } = &an.item(*id).kind {
                Some((name.text.as_str(), *id))
            } else {
                None
            }
        })
        .collect();
    let unit = |id: ItemId| -> Unit {
        let own = (iface(id) == Some(IfaceKind::Component)).then(|| lay.of.get(&named(an, id))).flatten();
        match own.or_else(|| lay.pkg.get(&package(id))) {
            Some(s) if declared.contains_key(s.as_str()) => Unit::Sub(s.clone()),
            _ => Unit::Pkg(package(id)),
        }
    };
    // Stores and externals are boxes of their own: what the system stands on.
    let outside =
        |id: ItemId| matches!(&an.item(id).kind, ItemKind::Store { .. }) || iface(id) == Some(IfaceKind::External);

    let mut m = ContractMap::empty("system", "");
    m.syntax_errors = an.file_ids().iter().map(|f| an.file(*f).parse.errors.len()).sum();

    // ------------------------------------------------------------ boxes
    let mut holds: BTreeMap<Unit, Vec<ItemId>> = BTreeMap::new();
    for id in all.iter().copied().filter(|id| iface(*id).is_some() && !outside(*id)) {
        holds.entry(unit(id)).or_default().push(id);
    }
    let mut units: Vec<Unit> =
        lay.subsystems.iter().filter(|s| declared.contains_key(s.as_str())).map(|s| Unit::Sub(s.clone())).collect();
    units.extend(holds.keys().filter(|u| matches!(u, Unit::Pkg(_))).cloned());
    for u in &units {
        let mine = holds.get(u).cloned().unwrap_or_default();
        let of = |k: &[IfaceKind]| -> Vec<String> {
            mine.iter().filter(|i| iface(**i).is_some_and(|x| k.contains(&x))).map(|i| named(an, *i)).collect()
        };
        let (what, pkg, at) = match u {
            Unit::Sub(s) => {
                let at = declared[s.as_str()];
                (
                    lay.rank(s).filter(|_| lay.layered).map_or("subsystem".to_string(), |r| format!("layer {}", r + 1)),
                    package(at),
                    at,
                )
            }
            Unit::Pkg(p) => ("package".to_string(), p.clone(), mine[0]),
        };
        let found: Vec<(FileId, Diagnostic)> = diags
            .iter()
            .filter(|(f, d)| an.file(*f).package == pkg && matches!(d.severity, Severity::Error | Severity::Warning))
            .cloned()
            .collect();
        let mut note = vec![what];
        note.extend(Some(of(&[IfaceKind::Component]).join(", ")).filter(|s| !s.is_empty()));
        note.extend(counted("contract", &of(&[IfaceKind::Interface, IfaceKind::Surface])));
        note.extend(counted("screen", &of(&[IfaceKind::View])));
        let count = |n: usize, what: &str| (n > 0).then(|| format!("{n} {what}{}", if n == 1 { "" } else { "s" }));
        let sums: Vec<String> =
            [count(promise_count(an, &pkg), "promise"), count(found.len(), "finding")].into_iter().flatten().collect();
        note.extend(Some(sums.join(" · ")).filter(|s| !s.is_empty()));
        let item = an.item(at);
        m.nodes.push(CNode {
            id: u.id(),
            label: u.name().to_string(),
            kind: CKind::Package,
            package: None,
            inside: None,
            note,
            rows: Vec::new(),
            doc: matches!(u, Unit::Sub(_)).then(|| summary(&item.doc)).flatten(),
            mark: if found.is_empty() { Mark::Plain } else { Mark::Bad },
            col: 0,
            order: m.nodes.len(),
            quiet: false,
            depth: None,
            opened_by: None,
            attrs: Vec::new(),
            stands_for: Some(pkg),
            fixed: lay.layered && matches!(u, Unit::Sub(_)),
            file: at.file,
            span: item.span,
        });
    }

    // ------------------------------------------------------------ lines
    // Every use between two boxes, gathered: what it's of, by the two ends and the kind.
    let mut uses: BTreeMap<(String, String, LinkKind), Vec<String>> = BTreeMap::new();
    let mut add = |from: String, to: String, kind, what: Vec<String>| {
        let v = uses.entry((from, to, kind)).or_default();
        what.into_iter().filter(|w| !w.is_empty()).for_each(|w| {
            if !v.contains(&w) {
                v.push(w)
            }
        });
    };
    let outer = |id: ItemId| format!("{} {}::{}", an.item(id).kind.keyword(), package(id), named(an, id));
    let mut written: BTreeMap<(String, String), BTreeSet<Unit>> = BTreeMap::new();
    for id in all.iter().copied().filter(|id| iface(*id).is_some() && !outside(*id)) {
        let from = unit(id);
        for t in touches(an, id) {
            if outside(t.to) {
                if t.kind == LinkKind::Writes {
                    for (table, _) in &t.tables {
                        written.entry((outer(t.to), table.clone())).or_default().insert(from.clone());
                    }
                }
                let what = if t.kind == LinkKind::Calls {
                    vec![t.op.unwrap_or_default()]
                } else {
                    t.tables.into_iter().map(|(x, _)| x).collect()
                };
                add(from.id(), outer(t.to), t.kind, what);
            } else if unit(t.to) != from {
                add(from.id(), unit(t.to).id(), t.kind, vec![named(an, t.to)]);
            }
        }
        let ItemKind::Iface { kind: IfaceKind::Component, members, .. } = &an.item(id).kind else { continue };
        for p in members.iter().filter_map(|m| if let Member::Provides(ps) = m { Some(ps) } else { None }).flatten() {
            let Some(Sym::Item(i)) = an.resolve_path(id.file, p) else { continue };
            if iface(i).is_some() && !outside(i) && unit(i) != from {
                add(from.id(), unit(i).id(), LinkKind::Provides, vec![named(an, i)]);
            }
        }
    }
    let between = uses.keys().any(|(a, b, _)| units.iter().any(|u| u.id() == *a) && units.iter().any(|u| u.id() == *b));
    let shared = uses
        .keys()
        .map(|(_, b, _)| b)
        .collect::<BTreeSet<_>>()
        .into_iter()
        .any(|b| uses.keys().filter(|(_, x, _)| x == b).map(|(a, ..)| a).collect::<BTreeSet<_>>().len() > 1);
    if units.len() < 2 || !(between || shared || !declared.is_empty()) {
        return None;
    }
    for id in all.iter().copied().filter(|id| outside(*id)) {
        let item = an.item(id);
        let node = outer(id);
        let kind = if iface(id).is_some() { CKind::External } else { CKind::Store };
        // Only the tables more than one writes: each package's map has its own.
        let mut rows = Vec::new();
        if let ItemKind::Store { frames, .. } = &item.kind {
            for f in frames {
                let Some(by) = written.get(&(node.clone(), f.name.text.clone())).filter(|by| by.len() > 1) else {
                    continue;
                };
                rows.push(CRow {
                    doc: summary(&f.doc),
                    writers: by.iter().map(|u| Writer { package: u.name().to_string(), names: Vec::new() }).collect(),
                    ..CRow::new(&node, &f.name.text, f.span)
                });
            }
        }
        let note = if let ItemKind::Store { store_kind, .. } = &item.kind {
            vec![format!("{} store", store_kind.text)]
        } else {
            Vec::new()
        };
        let order = m.nodes.len();
        m.nodes.push(CNode {
            id: node,
            label: named(an, id),
            kind,
            package: None,
            inside: None,
            note,
            rows,
            doc: summary(&item.doc),
            mark: Mark::Plain,
            col: 0,
            order,
            quiet: false,
            depth: None,
            opened_by: None,
            attrs: Vec::new(),
            stands_for: None,
            fixed: false,
            file: id.file,
            span: item.span,
        });
    }
    let layer = |id: &str| units.iter().find(|u| u.id() == id).map(|u| u.name().to_string()).unwrap_or_default();
    for ((from, to, kind), what) in uses {
        let noun = match kind {
            LinkKind::Writes | LinkKind::Reads => "table",
            LinkKind::Opens => "screen",
            _ => "contract",
        };
        let names = what.join(", ");
        let label = if what.len() > 2 { format!("{} {noun}s", what.len()) } else { names.clone() };
        let up = lay.upward(&layer(&from), &layer(&to));
        if up {
            let verb = if kind == LinkKind::Provides { "provides" } else { "uses" };
            let providers: Vec<ItemId> = all
                .iter()
                .copied()
                .filter(|i| iface(*i) == Some(IfaceKind::Component) && unit(*i).id() == from && provides(an, *i, &what))
                .collect();
            let who = providers.iter().map(|i| named(an, *i)).collect::<Vec<_>>().join(", ");
            let who = if who.is_empty() || kind != LinkKind::Provides { layer(&from) } else { who };
            let tail =
                if kind == LinkKind::Provides { format!(", which {} declares", layer(&to)) } else { String::new() };
            m.findings.push(format!("✗ {} → {}, up a layer: {who} {verb} {names}{tail}", layer(&from), layer(&to)));
            let loc =
                if kind == LinkKind::Provides { providers.first().map(|i| (i.file, an.item(*i).span)) } else { None }
                    .or_else(|| m.node(&from).map(|n| (n.file, n.span)));
            if let Some(loc) = loc {
                m.finding_spans.push(loc);
            }
        }
        m.links.push(CLink {
            detail: (what.len() > 2).then_some(names),
            mark: if up { Mark::Bad } else { Mark::Plain },
            ..CLink::new(&from, &to, kind, label)
        });
    }

    // ------------------------------------------------------------ rules
    for id in &all {
        let ItemKind::Rules { stmts } = &an.item(*id).kind else { continue };
        for e in stmts.iter().filter_map(|s| if let Stmt::Entry(e) = s { Some(e) } else { None }) {
            let ExprKind::Call(f, args) = &e.body.kind else { continue };
            let ExprKind::Path(f) = &f.kind else { continue };
            let named_by = |x: &Expr| -> Option<(String, bool)> {
                let ExprKind::Path(p) = &x.kind else { return None };
                match an.resolve_path(id.file, p) {
                    Some(Sym::Item(i)) => match &an.item(i).kind {
                        ItemKind::Subsystem { name, .. } => Some((Unit::Sub(name.text.clone()).id(), true)),
                        _ if outside(i) => Some((outer(i), false)),
                        _ => None,
                    },
                    _ => None,
                }
            };
            let ends: Vec<(String, bool)> = args.iter().filter_map(|a| named_by(&a.value)).collect();
            // The rest are about one package's things, and on its map.
            if !ends.iter().any(|(_, sub)| *sub) {
                continue;
            }
            let says: String =
                an.file(id.file).text[e.body.span.range()].split_whitespace().collect::<Vec<_>>().join(" ");
            let says = summary(&e.doc).unwrap_or(says);
            let name = e.name.text.clone();
            if f.text() == "layers" {
                m.notes.push(Note {
                    kind: "rule",
                    text: format!("{name}: {says}"),
                    mark: Mark::Plain,
                    file: id.file,
                    span: e.span,
                });
                continue;
            }
            let anchors = ends.iter().map(|(n, _)| Anchor { node: n.clone(), row: None }).collect();
            let i = m.promises.len();
            m.promises.push(Promise {
                name: name.clone(),
                kind: PromiseKind::Rule,
                says,
                group: "rules".into(),
                under: None,
                tol: None,
                anchors,
                binds: Vec::new(),
                mark: Mark::Plain,
                file: id.file,
                span: e.span,
            });
            let kind = match f.text().as_str() {
                "never_uses" => LinkKind::Never,
                "only_via" => LinkKind::Via,
                _ => continue,
            };
            let via = args
                .iter()
                .find(|a| a.name.as_ref().is_some_and(|n| n.text == "via"))
                .map(|a| an.file(id.file).text[a.value.span.range()].trim_matches(['[', ']']).to_string());
            if let [(a, _), (b, _), ..] = ends.as_slice() {
                m.links.push(CLink {
                    detail: via.map(|v| v.split_whitespace().collect::<Vec<_>>().join(" ")),
                    promise: Some(i),
                    ..CLink::new(a, b, kind, name)
                });
            }
        }
    }

    // Who uses the system, its layers as a stack, then what it stands on.
    columns(&mut m);
    if lay.layered {
        let stacked: BTreeSet<String> = m.nodes.iter().filter(|n| n.fixed).map(|n| n.id.clone()).collect();
        let used: BTreeSet<&String> = m.links.iter().filter(|l| stacked.contains(&l.from)).map(|l| &l.to).collect();
        let cols: Vec<usize> = m
            .nodes
            .iter()
            .map(|n| {
                if stacked.contains(&n.id) {
                    1
                } else if n.kind != CKind::Package || used.contains(&n.id) {
                    2
                } else {
                    0
                }
            })
            .collect();
        m.nodes.iter_mut().zip(cols).for_each(|(n, c)| n.col = c);
    }
    m.tables = promise_tables(&m);
    Some(m)
}

/// Whether a component provides one of the contracts named.
fn provides(an: &Analysis, id: ItemId, names: &[String]) -> bool {
    let ItemKind::Iface { members, .. } = &an.item(id).kind else { return false };
    members.iter().any(|m| matches!(m, Member::Provides(ps) if ps.iter().any(|p| names.contains(&p.last().text))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn analysis(files: &[(&str, &str)]) -> Analysis {
        let mut an = Analysis::new();
        for (p, t) in files {
            an.set_file(PathBuf::from(p), t.to_string());
        }
        an
    }

    #[test]
    fn has_system_map_matches_system_map() {
        let single = analysis(&[("/t/a.assay", "package a\ninterface A { fn f() }\n")]);
        assert!(!has_system_map(&single));
        assert!(system_map(&single, &[]).is_none());

        let disconnected = analysis(&[
            ("/t/a.assay", "package a\ninterface A { fn f() }\n"),
            ("/t/b.assay", "package b\ninterface B { fn f() }\n"),
        ]);
        assert!(!has_system_map(&disconnected));
        assert!(system_map(&disconnected, &[]).is_none());

        let connected = analysis(&[
            ("/t/a.assay", "package a\ninterface A { fn f() }\n"),
            ("/t/b.assay", "package b\nuse a::A\ncomponent B { uses A }\n"),
        ]);
        assert!(has_system_map(&connected));
        assert!(system_map(&connected, &[]).is_some());

        let shared_store = analysis(&[
            ("/t/s.assay", "package s\nstore db: postgres { frame t { id: id @key } }\n"),
            ("/t/a.assay", "package a\nuse s::db\ncomponent A { effects db.write(t) }\n"),
            ("/t/b.assay", "package b\nuse s::db\ncomponent B { effects db.read(t) }\n"),
        ]);
        assert!(has_system_map(&shared_store));
        assert!(system_map(&shared_store, &[]).is_some());

        let layered = analysis(&[
            ("/t/root.assay", "package app\nuse app::web::Web\nuse app::core::Core\nrules { r: layers(Web, Core) }\n"),
            (
                "/t/web.assay",
                "package app::web\nsubsystem Web { site }\ninterface Export { fn run() }\ncomponent site {}\n",
            ),
            (
                "/t/core.assay",
                "package app::core\nuse app::web::Export\nsubsystem Core { csv }\ncomponent csv { provides Export }\n",
            ),
        ]);
        assert!(has_system_map(&layered));
        let m = system_map(&layered, &[]).expect("layered system map");
        assert_eq!(m.finding_items().len(), m.findings.len());
        assert!(!m.finding_items().is_empty());
    }
}
