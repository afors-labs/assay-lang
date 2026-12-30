//! Coverage worked out from facts written by hand: what the spec covers, what covered code
//! reaches, what neither, and which of the spec's names have no code yet.

use assay_check::binding::binding_for;
use assay_check::diagnostics::Severity;
use assay_check::Analysis;
use assay_facts::coverage::{coverage, Coverage, Status};
use assay_facts::rules::read;
use assay_facts::*;
use std::path::PathBuf;

const SPEC: &str = r#"package shop

unit GBP
type Money = decimal @unit(GBP)
record Line { sku: id, qty: u32 }
store db: postgres {
    frame orders { id: id @key }
    frame refunds { id: id @key }
}
interface Pricer { fn price(l: Line) -> Money }
component Shop { provides Pricer }
component Billing { uses Pricer }
component Later { uses Pricer }

sketch "tax" {
    fn vat(m: Money) -> Money
}

bind shop = rust("x") {
    Billing = module("crate::billing")
}
"#;

fn at(line: u32) -> Loc {
    Loc { file: "src/lib.rs".into(), line, col: 1 }
}

fn func(name: &str, module: &str, owner: Option<&str>, implements: Option<&str>, line: u32) -> Function {
    Function {
        id: format!("{module}/{name}"),
        name: name.into(),
        module: module.into(),
        owner: owner.map(Into::into),
        owner_id: None,
        implements: implements.map(Into::into),
        is_async: false,
        visibility: Visibility::Public,
        at: at(line),
        refs: Vec::new(),
        uses: Vec::new(),
        scopes: Vec::new(),
    }
}

fn call(f: &mut Function, to: &Function) {
    f.refs.push(Ref { to: to.id.clone(), at: f.at.clone() });
}

fn facts() -> Facts {
    let item = |name: &str, module: &str, kind: CodeKind, line: u32| CodeItem {
        id: format!("{module}/{name}#"),
        name: name.into(),
        module: module.into(),
        kind,
        at: at(line),
        visibility: Visibility::Public,
    };
    let items = vec![
        item("Line", "", CodeKind::Type, 1),
        item("OrdersRow", "", CodeKind::Type, 2),
        item("Pricer", "", CodeKind::Trait, 3),
        item("Shop", "", CodeKind::Type, 4),
        // Implements Pricer, but the spec has no component for it.
        item("Discount", "", CodeKind::Type, 5),
        // Used only by Shop.
        item("Cache", "", CodeKind::Type, 6),
        // Used by nothing the spec covers.
        item("Audit", "admin", CodeKind::Type, 7),
        // In the module Billing is bound to.
        item("Invoice", "billing", CodeKind::Type, 8),
    ];
    let cache_get = func("Cache::get", "", Some("Cache"), None, 20);
    let round = func("round", "", None, None, 21);
    let mut price = func("Shop::price", "", Some("Shop"), Some("Pricer"), 22);
    call(&mut price, &round);
    price.refs.push(Ref { to: "/Cache#".into(), at: at(22) });
    let discount = func("Discount::price", "", Some("Discount"), Some("Pricer"), 23);
    let vat = func("vat", "", None, None, 24);
    let mut send = func("send", "", None, None, 25);
    send.uses.push(Use { effect: "net".into(), via: "std::net::TcpStream::connect".into(), at: at(25) });
    let mut flush = func("Audit::flush", "admin", Some("Audit"), None, 26);
    call(&mut flush, &send);
    let mut purge = func("purge", "admin", None, None, 27);
    purge.uses.push(Use { effect: "fs.write".into(), via: "std::fs::remove_file".into(), at: at(27) });
    let bill = func("bill", "billing", None, None, 28);
    let key = func("OrdersRow::key", "", Some("OrdersRow"), Some("Row"), 29);
    Facts {
        language: "rust".into(),
        package: "shop".into(),
        items,
        functions: vec![cache_get, round, price, discount, vat, send, flush, purge, bill, key],
        ..Facts::default()
    }
}

fn covered(facts: &Facts) -> Coverage {
    let mut an = Analysis::new();
    an.set_files([(PathBuf::from("/t/shop.assay"), SPEC.to_string())]);
    let f = an.file_id(std::path::Path::new("/t/shop.assay")).unwrap();
    let errors: Vec<_> =
        assay_check::diagnostics::diagnostics(&an, f).into_iter().filter(|d| d.severity == Severity::Error).collect();
    assert!(errors.is_empty(), "{errors:?}");
    let binding = binding_for(&an, "shop", "rust");
    coverage(&[&read(&an, &[f], binding.as_ref())], facts)
}

fn status(c: &Coverage, name: &str) -> (Status, String) {
    let p = c.parts.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no part {name}"));
    (p.status, p.by.clone())
}

#[test]
fn what_the_spec_names_is_covered() {
    let c = covered(&facts());
    let s = |_: &str, by: &str| (Status::Covered, by.to_string());
    assert_eq!(status(&c, "Line"), s("Line", "Line"));
    assert_eq!(status(&c, "Pricer"), s("Pricer", "Pricer"));
    assert_eq!(status(&c, "Shop"), s("Shop", "Shop"));
    // An implementation's method is its own type's, when the spec names the type.
    assert_eq!(status(&c, "Shop::price"), s("Shop::price", "Shop"));
    // A store's frame is its row type, and the row's methods go with it.
    assert_eq!(status(&c, "OrdersRow"), s("OrdersRow", "db.orders"));
    assert_eq!(status(&c, "OrdersRow::key"), s("OrdersRow::key", "db.orders"));
    // A component bound to a module is all of the module.
    assert_eq!(status(&c, "Invoice"), s("Invoice", "Billing"));
    assert_eq!(status(&c, "bill"), s("bill", "Billing"));
    // A sketch's function, at the crate root.
    assert_eq!(status(&c, "vat"), s("vat", "vat"));
    // A type the spec doesn't name: its method implementing Pricer is covered by the interface.
    assert_eq!(status(&c, "Discount").0, Status::NotCovered);
    assert_eq!(status(&c, "Discount::price"), s("Discount::price", "Pricer"));
}

#[test]
fn what_covered_code_uses_is_reached() {
    let c = covered(&facts());
    assert_eq!(status(&c, "round"), (Status::Reached, "Shop::price".into()));
    // A type reached brings its methods.
    assert_eq!(status(&c, "Cache"), (Status::Reached, "Shop::price".into()));
    assert_eq!(status(&c, "Cache::get"), (Status::Reached, "Shop::price".into()));
}

#[test]
fn the_rest_is_not_covered_with_what_it_does() {
    let c = covered(&facts());
    for n in ["Audit", "Audit::flush", "purge", "send"] {
        assert_eq!(status(&c, n).0, Status::NotCovered, "{n}");
    }
    let part = |n: &str| c.parts.iter().find(|p| p.name == n).unwrap();
    // Effects through calls count, and a type has what its methods have.
    assert_eq!(part("Audit::flush").effects, vec!["net"]);
    assert_eq!(part("Audit").effects, vec!["net"]);
    assert_eq!(part("purge").effects, vec!["fs.write"]);
    assert_eq!(part("Audit::flush").owner.as_deref(), Some("admin/Audit#"));
    assert_eq!((c.count(false, Status::NotCovered), c.count(true, Status::NotCovered)), (2, 3));
}

#[test]
fn names_with_no_code_are_listed() {
    let c = covered(&facts());
    // Not `Money`: a refinement of `decimal` has no code of its own.
    let names: Vec<&str> = c.missing.iter().map(|m| m.name.as_str()).collect();
    assert_eq!(names, vec!["db.refunds", "Later"]);
}

#[test]
fn the_same_code_under_two_specs_is_covered_once() {
    let f = facts();
    let mut an = Analysis::new();
    an.set_files([
        (PathBuf::from("/t/shop.assay"), SPEC.to_string()),
        (PathBuf::from("/u/audit.assay"), "package audit\n\ncomponent Audit {}\n".to_string()),
    ]);
    let a = an.file_id(std::path::Path::new("/t/shop.assay")).unwrap();
    let b = an.file_id(std::path::Path::new("/u/audit.assay")).unwrap();
    let shop = read(&an, &[a], binding_for(&an, "shop", "rust").as_ref());
    let audit = read(&an, &[b], None);
    let c = coverage(&[&shop, &audit], &f);
    assert_eq!(status(&c, "Audit"), (Status::Covered, "Audit".into()));
    assert_eq!(status(&c, "Audit::flush"), (Status::Covered, "Audit".into()));
    // What Audit's code calls is reached now.
    assert_eq!(status(&c, "send"), (Status::Reached, "Audit::flush".into()));
}

#[test]
fn the_public_share_ignores_private_code() {
    let mut f = facts();
    let all = covered(&f);
    let uncovered: Vec<&str> = all.uncovered_public().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(uncovered, vec!["Discount", "Audit", "send", "Audit::flush", "purge"]);
    let (done, total, pct) = all.public_percent();
    assert_eq!(total, all.parts.len());
    assert_eq!(done, total - 5);
    assert!((pct - done as f64 * 100.0 / total as f64).abs() < 1e-9);

    // Private and `pub(crate)` code that no covered code uses changes nothing about the public share.
    for it in f.items.iter_mut().filter(|i| i.name == "Audit") {
        it.visibility = Visibility::Private;
    }
    for func in f.functions.iter_mut().filter(|x| ["Audit::flush", "purge"].contains(&x.name.as_str())) {
        func.visibility = if func.name == "purge" { Visibility::Crate } else { Visibility::Private };
    }
    let c = covered(&f);
    let uncovered: Vec<&str> = c.uncovered_public().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(uncovered, vec!["Discount", "send"]);
    let (done2, total2, pct2) = c.public_percent();
    assert_eq!((done2, total2), (done, total - 3));
    assert!(pct2 > pct);
    // The part carries what it was declared as, for the report and the JSON.
    let vis = |n: &str| c.parts.iter().find(|p| p.name == n).unwrap().visibility;
    assert_eq!((vis("Audit"), vis("purge"), vis("send")), (Visibility::Private, Visibility::Crate, Visibility::Public));
}

#[test]
fn items_in_a_module_the_binding_could_not_read_count_against_the_minimum() {
    // A macro-made `pub mod` full of uncovered public items reads as private; the share of public
    // items must not rise because of it (fail closed), while the part keeps its private visibility.
    let mut f = facts();
    f.items.iter_mut().for_each(|i| i.visibility = Visibility::Private);
    f.functions.iter_mut().for_each(|i| i.visibility = Visibility::Private);
    assert_eq!(covered(&f).public_percent(), (0, 0, 100.0));
    f.unread_modules = vec!["admin".into()];
    let c = covered(&f);
    let (done, total, pct) = c.public_percent();
    let names: Vec<&str> = c.uncovered_public().iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, vec!["Audit", "Audit::flush", "purge"]);
    assert_eq!((done, total), (0, 3));
    assert!(pct < 100.0);
    assert!(c.parts.iter().filter(|p| p.module == "admin").all(|p| p.visibility == Visibility::Private));
    // Only that module and what is under it: `administrator` is not `admin`.
    f.unread_modules = vec!["adm".into()];
    assert_eq!(covered(&f).public_percent(), (0, 0, 100.0));
}

#[test]
fn no_public_code_is_fully_covered() {
    let mut f = facts();
    f.items.iter_mut().for_each(|i| i.visibility = Visibility::Private);
    f.functions.iter_mut().for_each(|i| i.visibility = Visibility::Private);
    assert_eq!(covered(&f).public_percent(), (0, 0, 100.0));
}
