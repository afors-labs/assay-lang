//! `rules` and `effects` checked against facts written by hand, as any binding could give them.

use assay_check::binding::binding_for;
use assay_check::Analysis;
use assay_facts::rules::{read, Status, Verdict};
use assay_facts::*;
use std::path::PathBuf;

const SPEC: &str = r#"package shop

store db: postgres { frame orders { id: id @key } }
interface Checkout { fn place(n: u32) -> u32 }
component Api { uses Checkout }
component Shop {
    provides Checkout
    effects db.write(orders)
}
component Relay {
    effects db.write(orders)
}
component Later { uses Checkout }
subsystem Edge { Api }
subsystem Core { Shop, Relay }

rules {
    api_no_db: never_uses(Api, db)
    api_not_shop: never_uses(Api, Shop)
    layering: layers(Edge, Core)
    only_relay_net: only_effect(Relay, net)
    later_no_db: never_uses(Later, db)
    moved: never_uses(Api, db) except { Api::handle, Api::legacy } because "being moved to Shop"
    part_moved: never_uses(Api, db) except { Api::legacy } because "being moved to Shop"
    via_direct: only_via(Api, Shop, via: [Edge])
    via_op: only_via(Api, Shop, via: [Shop::place])
    via_component: only_via(Core, db, via: [Shop])
    via_wrong_component: only_via(Core, db, via: [Relay])
    via_transitive: only_via(Api, Relay, via: [Edge])
    via_excepted: only_via(Api, Shop, via: [Edge]) except { Api::handle } because "being moved"
    via_planned: only_via(Later, Shop, via: [Edge])
    store_never_uses: never_uses(db, Api)
    store_only_via: only_via(db, Api, via: [Shop])
}

bind shop = rust("x") {
    Shop = module("crate::shop")
    Edge = module("crate::edge")
}
"#;

fn at(line: u32) -> Loc {
    Loc { file: "src/lib.rs".into(), line, col: 5 }
}

fn func(id: &str, name: &str, module: &str, owner: Option<&str>) -> Function {
    Function {
        id: id.into(),
        name: name.into(),
        module: module.into(),
        owner: owner.map(Into::into),
        owner_id: None,
        implements: None,
        is_async: false,
        visibility: Visibility::Public,
        at: at(1),
        refs: Vec::new(),
        uses: Vec::new(),
        scopes: Vec::new(),
    }
}

fn uses(effect: &str, via: &str, line: u32) -> Use {
    Use { effect: effect.into(), via: via.into(), at: at(line) }
}

/// Api queries the database itself (twice) and calls into Shop; Shop calls back up into Api;
/// Relay and a stray function both use the network.
fn facts() -> Facts {
    let item = |id: &str, name: &str, module: &str| CodeItem {
        id: id.into(),
        name: name.into(),
        module: module.into(),
        kind: CodeKind::Type,
        at: at(1),
        visibility: Visibility::Public,
    };
    let mut handle = func("Api::handle", "Api::handle", "", Some("Api"));
    handle.refs.push(Ref { to: "shop::Shop::place".into(), at: at(10) });
    handle.uses.push(uses("db", "sqlx::query", 11));
    let mut legacy = func("Api::legacy", "Api::legacy", "", Some("Api"));
    legacy.uses.push(uses("db", "sqlx::query", 20));
    // Api calls its own helper, which calls Relay: a direct reference, one step removed.
    handle.refs.push(Ref { to: "Api::helper".into(), at: at(71) });
    let mut helper = func("Api::helper", "Api::helper", "", Some("Api"));
    helper.refs.push(Ref { to: "Relay#".into(), at: at(70) });
    let mut place = func("shop::Shop::place", "Shop::place", "shop", Some("Shop"));
    place.uses.push(uses("db", "sqlx::query", 30));
    place.refs.push(Ref { to: "Api::handle".into(), at: at(31) });
    let mut send = func("Relay::send", "Relay::send", "", Some("Relay"));
    send.uses.push(uses("net", "reqwest::get", 40));
    // In the module Edge is bound to: a second way down into Shop's code, and up again.
    let mut route = func("edge::route", "route", "edge", None);
    route.refs.push(Ref { to: "shop::Shop::place".into(), at: at(60) });
    place.refs.push(Ref { to: "edge::route".into(), at: at(32) });
    let mut stray = func("ping", "ping", "", None);
    stray.uses.push(uses("net", "std::net::TcpStream::connect", 50));
    Facts {
        language: "rust".into(),
        package: "shop".into(),
        items: vec![item("Api#", "Api", ""), item("Relay#", "Relay", ""), item("shop/Shop#", "Shop", "shop")],
        functions: vec![handle, legacy, place, send, stray, route, helper],
        ..Facts::default()
    }
}

fn verdicts(facts: Result<&Facts, &str>) -> Vec<Verdict> {
    let mut an = Analysis::new();
    an.set_files([(PathBuf::from("/t/shop.assay"), SPEC.to_string())]);
    let f = an.file_id(std::path::Path::new("/t/shop.assay")).unwrap();
    let binding = binding_for(&an, "shop", "rust");
    assert!(binding.is_some());
    read(&an, &[f], binding.as_ref()).check(facts)
}

fn get<'a>(vs: &'a [Verdict], name: &str) -> &'a Verdict {
    vs.iter().find(|v| v.name == name).unwrap_or_else(|| panic!("no verdict for {name}"))
}

#[test]
fn a_component_that_queries_the_store_breaks_never_uses() {
    let vs = verdicts(Ok(&facts()));
    let v = get(&vs, "api_no_db");
    assert_eq!(v.status, Status::Violated);
    let lines: Vec<u32> = v.sites.iter().map(|s| s.at.line).collect();
    assert_eq!(lines, vec![11, 20]);
    assert!(
        v.sites[0].message.contains("`Api` uses `db` in `Api::handle`, through `sqlx::query`"),
        "{}",
        v.sites[0].message
    );
    // Shop is bound to a module: Api's call into it counts.
    let v = get(&vs, "api_not_shop");
    assert_eq!(v.status, Status::Violated);
    assert_eq!(v.sites.len(), 1);
    assert!(v.sites[0].message.contains("refers to `Shop::place`"), "{}", v.sites[0].message);
}

#[test]
fn a_lower_layer_referring_up_breaks_layers() {
    let vs = verdicts(Ok(&facts()));
    let v = get(&vs, "layering");
    assert_eq!(v.status, Status::Violated);
    // Edge is bound to a module, so its code is `edge::route` (not Api): only the call up
    // into it counts, and Shop's call to `Api::handle` is no longer across layers.
    assert_eq!(v.sites.len(), 1, "{:?}", v.sites);
    assert_eq!(v.sites[0].at.line, 32);
    assert!(
        v.sites[0].message.contains("`Core` uses `Edge` in `Shop::place`: it refers to `route`"),
        "{}",
        v.sites[0].message
    );
    assert!(v.sites[0].message.ends_with("a layer above"));
}

#[test]
fn only_effect_reports_the_effect_outside_its_component() {
    let vs = verdicts(Ok(&facts()));
    let v = get(&vs, "only_relay_net");
    assert_eq!(v.status, Status::Violated);
    assert_eq!(v.sites.iter().map(|s| s.at.line).collect::<Vec<_>>(), vec![50]);
}

#[test]
fn except_names_functions_and_every_site_excepted_is_excepted() {
    let vs = verdicts(Ok(&facts()));
    assert_eq!(get(&vs, "moved").status, Status::Excepted);
    let v = get(&vs, "part_moved");
    assert_eq!(v.status, Status::Violated);
    assert_eq!(v.sites.iter().map(|s| (s.at.line, s.excepted)).collect::<Vec<_>>(), vec![(11, false), (20, true)]);
}

#[test]
fn a_rule_about_a_component_the_code_lacks_is_planned() {
    let vs = verdicts(Ok(&facts()));
    let v = get(&vs, "later_no_db");
    assert_eq!(v.status, Status::Planned);
    assert_eq!(v.why, "`Later` isn't in the code yet");
    assert_eq!(get(&vs, "via_planned").status, Status::Planned);
}

#[test]
fn effects_lines_hold_or_name_what_they_forbid() {
    let vs = verdicts(Ok(&facts()));
    // Shop writes the database, which its list allows (`db` is any database access).
    assert_eq!(get(&vs, "Shop_effects").status, Status::Holds);
    let v = get(&vs, "Relay_effects");
    assert_eq!(v.status, Status::Violated);
    assert!(
        v.sites[0].message.contains("`Relay::send` uses the network through `reqwest::get`"),
        "{}",
        v.sites[0].message
    );
    assert!(v.sites[0].message.contains("`effects db.write` doesn't allow it"), "{}", v.sites[0].message);
}

#[test]
fn without_facts_every_entry_is_unchecked_and_says_why() {
    let vs = verdicts(Err("rust-analyzer isn't installed"));
    assert_eq!(vs.len(), 18);
    assert!(vs.iter().all(|v| v.status == Status::Unchecked && v.why == "rust-analyzer isn't installed"));
}

#[test]
fn only_via_reports_a_direct_reference_with_what_it_reached() {
    let vs = verdicts(Ok(&facts()));
    let v = get(&vs, "via_direct");
    assert_eq!(v.status, Status::Violated);
    assert_eq!(v.sites.iter().map(|s| s.at.line).collect::<Vec<_>>(), vec![10]);
    let m = &v.sites[0].message;
    assert!(m.contains("`Api` uses `Shop` directly in `Api::handle`: it refers to `Shop::place`, not via Edge"), "{m}");
}

#[test]
fn only_via_holds_for_a_listed_operation_and_a_listed_component() {
    let vs = verdicts(Ok(&facts()));
    // Api::handle calls the listed `Shop::place` itself.
    assert_eq!(get(&vs, "via_op").status, Status::Holds);
    // Shop's own database use is Core's, made from the listed Shop; Relay's list excludes it.
    assert_eq!(get(&vs, "via_component").status, Status::Holds);
    let v = get(&vs, "via_wrong_component");
    assert_eq!(v.status, Status::Violated);
    assert_eq!(v.sites.iter().map(|s| s.at.line).collect::<Vec<_>>(), vec![30]);
}

#[test]
fn only_via_follows_a_path_through_a_helper_of_a_as_a_violation() {
    let vs = verdicts(Ok(&facts()));
    // Api::handle -> Api::helper -> Relay::send: reported at the helper's call, not the first.
    let v = get(&vs, "via_transitive");
    assert_eq!(v.status, Status::Violated);
    assert_eq!(v.sites.iter().map(|s| s.at.line).collect::<Vec<_>>(), vec![70]);
}

#[test]
fn only_via_takes_except_like_the_other_rules() {
    let vs = verdicts(Ok(&facts()));
    assert_eq!(get(&vs, "via_excepted").status, Status::Excepted);
}

#[test]
fn a_store_as_the_first_name_is_unchecked_not_holds() {
    // `Target::Store` has no code to look through: saying "holds" would claim a check that never ran.
    let vs = verdicts(Ok(&facts()));
    for name in ["store_never_uses", "store_only_via"] {
        let v = get(&vs, name);
        assert_eq!(v.status, Status::Unchecked, "{name}");
        assert!(v.why.contains("must be code, not a store"), "{}", v.why);
    }
}
