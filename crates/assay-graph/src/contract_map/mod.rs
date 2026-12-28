//! The contract map (reference §17): a package drawn as its contracts. An interface is the
//! unit: a frame with its operations as rows and its providers inside it. The map reads left
//! to right as a request travels: who calls, the contract, who answers, what that touches.
//!
//! It shows what the spec says, not where it's written: no file appears in it, and splitting a
//! package over more files changes nothing. Records, enums, types and units aren't drawn; an
//! operation's signature names them.
//!
//! - A solid arrow is a call or a write, a dotted line a check that ties two things together,
//!   and a dashed line with ✕ a prohibition (`never_uses`).
//! - A chip is a named promise (an entry of `laws`, `invariants`, `rules`, `budgets` or
//!   `formula`), drawn on what it's about. A contract's promise table says which provider each
//!   one binds.
//! - Another package that calls or writes something here is one box, left of what it uses.
//! - Views are laid out as a sitemap: a column per step from a way in (`@entry`), each view
//!   beside the one that opens it first. When they call many contracts of another package,
//!   those are one box too, with a row for each. What leads where is written on the rows; the
//!   lines are there for an editor to show.
//! - Whatever is named in the package and has nowhere to sit is a note under the map, so
//!   nothing is left out silently.
//!
//! `system_map` draws the whole project with the same marks.

mod build;
mod layout;
mod model;
mod svg;
mod text;

pub use build::{contract_map, promise_count};
pub(crate) use build::{named, promise_tables, touches};
pub(crate) use layout::{columns, first_ways};
pub use model::{
    Anchor, CKind, CLink, CNode, CRow, ContractMap, Finding, LinkKind, Note, Promise, PromiseKind, PromiseTable, Writer,
};
pub(crate) use svg::wide;
pub use svg::{svg, tables_html, STYLE};
pub use text::{json, text};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::Mark;
    use assay_check::analysis::{Analysis, FileId};
    use assay_check::diagnostics::{Diagnostic, Severity};
    use assay_syntax::Span;
    use std::path::PathBuf;

    #[test]
    fn svg_handles_fixed_quiet_node_in_middle_column() {
        let mut m = ContractMap::empty("system", "");
        let mk = |id: &str, col: usize, fixed: bool, quiet: bool| CNode {
            id: id.into(),
            label: id.into(),
            kind: CKind::Package,
            package: None,
            inside: None,
            note: Vec::new(),
            rows: Vec::new(),
            doc: None,
            mark: Mark::Plain,
            col,
            order: col,
            quiet,
            depth: None,
            opened_by: None,
            attrs: Vec::new(),
            stands_for: None,
            fixed,
            file: FileId(0),
            span: Span::new(0, 0),
        };
        m.nodes.push(mk("left", 0, false, false));
        m.nodes.push(mk("middle", 1, true, true));
        m.nodes.push(mk("right", 2, false, false));
        m.links.push(CLink::new("left", "right", LinkKind::Calls, "op"));

        let out = svg(&m, true);
        assert!(out.contains("<svg"), "{out}");
        assert!(!out.contains("NaN"), "{out}");
    }

    #[test]
    fn promise_count_matches_contract_map_across_all_block_kinds() {
        let mut an = Analysis::new();
        an.set_file(
            PathBuf::from("/t/base.assay"),
            "package base
store shared: postgres { frame rows { id: id @key } }
interface Remote { fn ping() }
"
            .into(),
        );
        an.set_file(
            PathBuf::from("/t/app.assay"),
            "package app
use base::{shared, Remote}
store db: postgres { frame orders { id: id @key } }
interface Orders { fn place(n: id) }
component svc {
    provides Orders
    uses Remote
    effects db.write(orders), shared.write(rows)
}
laws for o: Orders, n: id {
    idemp: idempotent(o.place(n))
}
laws for x: i64 {
    unanchored: x == x
    anchored: count(db.orders) >= 0
}
formula svc.place {
    bounded: true
}
invariants {
    non_empty: count(db.orders) >= 0
    abstract_only: true
}
budgets {
    fast: count(db.orders) < 100
}
rules {
    no_remote: never_uses(svc, Remote)
    on_local: not_inside(db.orders, scope: lock)
    unanchored_rule: not_inside(net, scope: lock)
}
sketch \"proto\" {
    goal: \"try it\"
    skip: [\"auth\"]
    check_a: true
    laws {
        law_a: true
    }
}
"
            .into(),
        );
        an.set_file(PathBuf::from("/t/empty.assay"), "package empty\nrecord R { x: i64 }\n".into());

        for pkg in ["base", "app", "empty"] {
            let expected = contract_map(&an, pkg, &[]).promises.len();
            let got = promise_count(&an, pkg);
            assert_eq!(got, expected, "promise_count mismatch for package `{pkg}`");
        }
    }

    #[test]
    fn finding_items_preserve_locations() {
        let mut an = Analysis::new();
        let f = an.set_file(PathBuf::from("/t/a.assay"), "package a\ninterface Api { fn go() }\n".into());
        let span = Span::new(10, 20);
        let d = Diagnostic {
            code: "N001",
            severity: Severity::Error,
            span,
            message: "bad thing".into(),
            fixes: Vec::new(),
        };
        let m = contract_map(&an, "a", &[(f, d)]);
        let items = m.finding_items();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].text, m.findings[0]);
        assert_eq!(items[0].file, f);
        assert_eq!(items[0].span, span);
    }
}
