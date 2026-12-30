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
    handle.uses.push(uses("db.write(orders)", "sqlx::query", 11));
    let mut legacy = func("Api::legacy", "Api::legacy", "", Some("Api"));
    legacy.uses.push(uses("db.write(orders)", "sqlx::query", 20));
    // Api calls its own helper, which calls Relay: a direct reference, one step removed.
    handle.refs.push(Ref { to: "Api::helper".into(), at: at(71) });
    let mut helper = func("Api::helper", "Api::helper", "", Some("Api"));
    helper.refs.push(Ref { to: "Relay#".into(), at: at(70) });
    let mut place = func("shop::Shop::place", "Shop::place", "shop", Some("Shop"));
    place.uses.push(uses("db.write(orders)", "sqlx::query", 30));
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
    // Shop writes `orders`, which its list allows.
    assert_eq!(get(&vs, "Shop_effects").status, Status::Holds);
    let v = get(&vs, "Relay_effects");
    assert_eq!(v.status, Status::Violated);
    assert!(
        v.sites[0].message.contains("`Relay::send` uses the network through `reqwest::get`"),
        "{}",
        v.sites[0].message
    );
    assert!(v.sites[0].message.contains("`effects db.write(orders)` doesn't allow it"), "{}", v.sites[0].message);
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

/// Shop's `effects db.write(orders)` and an `only_effect` by table, against functions that touch
/// different tables.
const TABLES_SPEC: &str = r#"package shop

store db: postgres { frame orders { id: id @key } }
component Shop {
    effects db.write(orders)
}
component Outbox {
    effects db.write(outbox), db.read
}
component Reader {
    effects db.read(orders)
}
component Cols {
    effects db.write(orders.status)
}
component Gate {
    effects db.read, db.write(orders)
}
component Wide {
    effects db.read, db.write
}
component Whole {
    effects db
}
component ReadOnly {
    effects db.read
}

rules {
    only_outbox: only_effect(Outbox, db.write(outbox))
    only_outbox_col: only_effect(Outbox, db.write(outbox.sent))
}

bind shop = rust("x") {
    Shop = module("crate::shop")
    Outbox = module("crate::outbox")
    Reader = module("crate::reader")
    Cols = module("crate::cols")
    Gate = module("crate::gate")
    Wide = module("crate::wide")
    Whole = module("crate::whole")
    ReadOnly = module("crate::ro")
}
"#;

fn table_verdicts(functions: Vec<Function>) -> Vec<Verdict> {
    let facts = Facts { language: "rust".into(), package: "shop".into(), functions, ..Facts::default() };
    let mut an = Analysis::new();
    an.set_files([(PathBuf::from("/t/shop.assay"), TABLES_SPEC.to_string())]);
    let f = an.file_id(std::path::Path::new("/t/shop.assay")).unwrap();
    let binding = binding_for(&an, "shop", "rust");
    read(&an, &[f], binding.as_ref()).check(Ok(&facts))
}

fn in_module(name: &str, module: &str, effects: &[&str]) -> Function {
    let mut f = func(&format!("{module}::{name}"), name, module, None);
    for (i, e) in effects.iter().enumerate() {
        f.uses.push(uses(e, "sqlx::query", 10 + i as u32));
    }
    f
}

#[test]
fn effects_by_table_hold_for_the_listed_table_and_fail_for_another() {
    let vs = table_verdicts(vec![
        in_module("place", "shop", &["db.write(orders)", "db.write(orders.status)", "db.connect"]),
        in_module("scan", "reader", &["db.read(orders)"]),
        in_module("sync", "outbox", &["db.write(outbox.sent)", "db.read(stock)"]),
        in_module("set", "cols", &["db.write(orders.status)"]),
        in_module("gate", "gate", &["db.read(stock)", "db.write(orders)"]),
    ]);
    for ok in ["Shop_effects", "Reader_effects", "Outbox_effects", "Cols_effects", "Gate_effects"] {
        assert_eq!(get(&vs, ok).status, Status::Holds, "{ok}: {:?}", get(&vs, ok).sites);
    }
    let vs = table_verdicts(vec![
        in_module("place", "shop", &["db.write(orders)", "db.write(stock)"]),
        in_module("scan", "reader", &["db.write(orders)"]),
        in_module("set", "cols", &["db.write(orders)"]),
    ]);
    let v = get(&vs, "Shop_effects");
    assert_eq!(v.status, Status::Violated);
    assert_eq!(v.sites.len(), 1, "{:?}", v.sites);
    assert_eq!(v.sites[0].at.line, 11);
    assert!(v.sites[0].message.contains("writes table `stock`"), "{}", v.sites[0].message);
    assert!(v.sites[0].message.contains("`effects db.write(orders)` doesn't allow it"), "{}", v.sites[0].message);
    assert_eq!(get(&vs, "Reader_effects").status, Status::Violated, "a read-only list forbids a write");
    assert_eq!(get(&vs, "Cols_effects").status, Status::Violated, "a column list forbids a whole-table write");
}

#[test]
fn unreadable_sql_fails_closed_against_a_list_of_tables() {
    let vs = table_verdicts(vec![
        in_module("place", "shop", &["db"]),
        in_module("gate", "gate", &["db"]),
        in_module("sync", "outbox", &["db"]),
        in_module("wide", "wide", &["db", "db.read(stock)"]),
        in_module("whole", "whole", &["db"]),
        in_module("ro", "ro", &["db"]),
    ]);
    let v = get(&vs, "Shop_effects");
    assert_eq!(v.status, Status::Violated);
    assert!(v.sites[0].message.contains("uses the database"), "{}", v.sites[0].message);
    // A list that names a table for one of its entries doesn't allow any table.
    assert_eq!(get(&vs, "Gate_effects").status, Status::Violated);
    assert_eq!(get(&vs, "Outbox_effects").status, Status::Violated);
    // Only a bare `db`, or a bare `db.read` and a bare `db.write` together, allows any table.
    assert_eq!(get(&vs, "Whole_effects").status, Status::Holds);
    assert_eq!(get(&vs, "Wide_effects").status, Status::Holds);
    // `db.read` alone no longer allows what might write.
    assert_eq!(get(&vs, "ReadOnly_effects").status, Status::Violated);
}

#[test]
fn only_effect_is_checked_by_table() {
    let vs = table_verdicts(vec![
        in_module("send", "outbox", &["db.write(outbox)"]),
        in_module("place", "shop", &["db.write(orders)", "db.read(outbox)"]),
    ]);
    assert_eq!(get(&vs, "only_outbox").status, Status::Holds, "{:?}", get(&vs, "only_outbox").why);
    let vs = table_verdicts(vec![
        in_module("send", "outbox", &["db.write(outbox)"]),
        in_module("place", "shop", &["db.write(outbox.sent)", "db.write(orders)"]),
        in_module("other", "reader", &["db"]),
    ]);
    let v = get(&vs, "only_outbox");
    assert_eq!(v.status, Status::Violated);
    // The column write and the unreadable access; not the write to `orders`.
    assert_eq!(v.sites.iter().map(|s| s.at.line).collect::<Vec<_>>(), vec![10, 10]);
    assert!(v.sites.iter().any(|s| s.message.contains("writes column `outbox.sent`")), "{:?}", v.sites);
    assert!(v.sites.iter().any(|s| s.message.contains("uses the database")), "{:?}", v.sites);
    // A write to a column of another table, or to the same table's other column, isn't it.
    let vs = table_verdicts(vec![
        in_module("send", "outbox", &["db.write(outbox.sent)"]),
        in_module("place", "shop", &["db.write(outbox.body)", "db.read(outbox.sent)"]),
    ]);
    assert_eq!(get(&vs, "only_outbox_col").status, Status::Holds);
}

fn spec_verdicts(spec: &str, functions: Vec<Function>) -> Vec<Verdict> {
    let facts = Facts { language: "rust".into(), package: "shop".into(), functions, ..Facts::default() };
    let mut an = Analysis::new();
    an.set_files([(PathBuf::from("/t/shop.assay"), spec.to_string())]);
    let f = an.file_id(std::path::Path::new("/t/shop.assay")).unwrap();
    let binding = binding_for(&an, "shop", "rust");
    read(&an, &[f], binding.as_ref()).check(Ok(&facts))
}

const ARGS_SPEC: &str = r#"package shop

store db: postgres { frame orders { id: id @key } }
component Quoted { effects db.write(orders) }
component Schema { effects db.write(public.orders.status) }
component Upper { effects db.write(Orders) }
component Net { effects net }

rules {
    scoped: not_inside(net, scope: lock(m))
    quoted_only: only_effect(Quoted, db.write("orders"))
    number_only: only_effect(Quoted, db.read(1))
    named_only: only_effect(Quoted, db.write(orders))
}

bind shop = rust("x") {
    Quoted = module("crate::quoted")
    Schema = module("crate::schema")
    Upper = module("crate::upper")
    Net = module("crate::net")
}
"#;

#[test]
fn m5_an_argument_that_isnt_a_name_is_unchecked_not_dropped() {
    let vs = spec_verdicts(
        ARGS_SPEC,
        vec![in_module("a", "quoted", &["db.write(orders)"]), in_module("b", "net", &["db.write(orders)"])],
    );
    // `db.write("orders")` was `db.write`, any table, and found a write to `stock` outside `Quoted`
    // all the same; with a number it was `db.read`. Neither is read as the wider effect now.
    for name in ["quoted_only", "number_only"] {
        let v = get(&vs, name);
        assert_eq!(v.status, Status::Unchecked, "{name}: {:?}", v.why);
        assert!(v.why.contains("isn't a name"), "{name}: {}", v.why);
    }
    assert_eq!(get(&vs, "named_only").status, Status::Violated);
}

#[test]
fn m6_a_schema_in_the_spec_is_refused_and_case_folds() {
    let vs = spec_verdicts(
        ARGS_SPEC,
        vec![in_module("a", "schema", &["db.write(orders.status)"]), in_module("b", "upper", &["db.write(orders)"])],
    );
    let v = get(&vs, "Schema_effects");
    assert_eq!(v.status, Status::Unchecked);
    assert!(v.why.contains("schemas are not yet supported"), "{}", v.why);
    // `Orders` in the spec is `orders`, as `INSERT INTO Orders` is in the code.
    assert_eq!(get(&vs, "Upper_effects").status, Status::Holds, "{:?}", get(&vs, "Upper_effects").sites);
}

#[test]
fn m7_a_scope_with_arguments_is_unchecked() {
    let vs = spec_verdicts(ARGS_SPEC, vec![in_module("a", "net", &["net"])]);
    let v = get(&vs, "scoped");
    assert_eq!(v.status, Status::Unchecked);
    assert!(v.why.contains("takes no arguments"), "{}", v.why);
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
