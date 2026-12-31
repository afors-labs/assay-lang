//! Completion and hover at marked positions (`$0`) in realistic specs.

use assay_ide::completion::complete;
use assay_ide::hover::hover;
use assay_ide::{Analysis, FileId};
use std::path::PathBuf;

const SHOP: &str = include_str!("../../../examples/shop/checkout.assay");
const PRICING: &str = include_str!("../../../examples/pricing/options.assay");

/// Loads `base` plus `extra` (containing `$0`) as one file and returns the cursor offset.
fn setup(base: &str, extra: &str) -> (Analysis, FileId, usize) {
    let text = format!("{base}\n{extra}");
    let off = text.find("$0").expect("cursor marker");
    let text = text.replace("$0", "");
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/test.assay"), text);
    (an, f, off)
}

fn labels(base: &str, extra: &str) -> Vec<String> {
    let (an, f, off) = setup(base, extra);
    complete(&an, f, off).into_iter().map(|c| c.label).collect()
}

fn hover_md(base: &str, extra: &str) -> String {
    let (an, f, off) = setup(base, extra);
    hover(&an, f, off).map(|t| t.markdown).unwrap_or_default()
}

fn has(v: &[String], want: &[&str]) {
    for w in want {
        assert!(v.iter().any(|l| l == w), "missing `{w}` in {v:?}");
    }
}

#[test]
fn store_members() {
    let v = labels(SHOP, "invariants {\n    x: count(db.$0) > 0\n}");
    has(&v, &["orders", "stock", "outbox"]);
}

#[test]
fn table_projection() {
    let v = labels(SHOP, "invariants {\n    x: count(db.orders.$0) > 0\n}");
    has(&v, &["id", "customer", "state", "total", "idem_key"]);
}

#[test]
fn row_fields_in_filter() {
    let v = labels(SHOP, "invariants {\n    x: count(db.orders where .$0) > 0\n}");
    has(&v, &["idem_key", "state"]);
}

#[test]
fn recorded_call_fields() {
    let v = labels(SHOP, "invariants {\n    x: count(Payments.charge where .$0) > 0\n}");
    has(&v, &["amount", "idem_key", "ok"]);
}

#[test]
fn quantifier_variable_on_unfinished_line() {
    let v = labels(SHOP, "invariants {\n    x: for o in db.orders where o.$0\n}");
    has(&v, &["state", "total"]);
}

#[test]
fn binder_operations_and_call_results() {
    let v = labels(PRICING, "laws for q: Pricer, o: OptionSpec, m: Market {\n    a: q.$0\n}");
    has(&v, &["price", "greeks"]);
    let v = labels(PRICING, "laws for q: Pricer, o: OptionSpec, m: Market {\n    a: q.greeks(o, m).$0\n}");
    has(&v, &["delta", "gamma"]);
    let v =
        labels(PRICING, "laws for q: Pricer, o: OptionSpec, m: Market {\n    let g = q.greeks(o, m)\n    a: g.$0\n}");
    has(&v, &["delta", "gamma"]);
}

#[test]
fn enum_variants_after_path() {
    let v = labels(PRICING, "laws for o: OptionSpec {\n    a: o.right == Right::$0\n}");
    has(&v, &["Call", "Put"]);
}

#[test]
fn effects_and_tolerances() {
    let v = labels(SHOP, "component Z { effects $0 }");
    has(&v, &["none", "net", "db.write", "clock"]);
    let v = labels(PRICING, "laws for o: OptionSpec {\n    a: o.strike == 1.0  tol $0\n}");
    has(&v, &["rel", "abs", "ulps", "exact"]);
}

#[test]
fn entry_qualifiers_follow_the_property() {
    let v = labels(PRICING, "laws for o: OptionSpec {\n    a: o.strike > 1.0 $0\n}");
    has(&v, &["given", "where", "under", "tol", "except", "because"]);
    // `under` only on a law's entry.
    let v = labels(PRICING, "invariants {\n    a: 1 > 0 $0\n}");
    has(&v, &["given", "tol"]);
    assert!(!v.iter().any(|l| l == "under"), "{v:?}");
    // Hover tells an entry's `where` from a filter.
    let md = hover_md(PRICING, "laws for o: OptionSpec, xs: List<OptionSpec> {\n    a: count(xs where .strike > 1.0) >= 0 wh$0ere o.strike > 1.0\n}");
    assert!(md.contains("here: *entry*"), "{md}");
    let md = hover_md(PRICING, "laws for o: OptionSpec, xs: List<OptionSpec> {\n    a: count(xs wh$0ere .strike > 1.0) >= 0 where o.strike > 1.0\n}");
    assert!(md.contains("here: *filter*"), "{md}");
}

#[test]
fn attributes_in_interface() {
    let v = labels(SHOP, "interface Q {\n    @$0\n}");
    has(&v, &["concurrency", "delivery", "retries", "cancel_safe"]);
}

#[test]
fn types_after_colon() {
    let v = labels(SHOP, "record R { a: $0 }");
    has(&v, &["f64", "List", "Line", "OrderState"]);
}

#[test]
fn top_level_keywords() {
    let v = labels(SHOP, "$0");
    has(&v, &["laws", "interface", "invariants", "rules"]);
}

#[test]
fn rules_snippets() {
    let v = labels(SHOP, "rules {\n    $0\n}");
    has(&v, &["…: never_uses", "…: layers", "…: not_inside"]);
}

#[test]
fn record_fields_in_update() {
    let v = labels(PRICING, "laws for o: OptionSpec {\n    a: o with { $0 }\n}");
    has(&v, &["right", "strike", "expiry"]);
}

#[test]
fn hover_keyword_roles() {
    let md = hover_md(SHOP, "invariants {\n    x: count(db.orders wh$0ere .idem_key == \"k\") > 0\n}");
    assert!(md.contains("filter"), "{md}");
    let md = hover_md(PRICING, "laws for o: OptionSpec wh$0ere o.expiry > 0.0 {\n    a: true\n}");
    assert!(md.contains("condition"), "{md}");
    let md = hover_md(SHOP, "invariants {\n    x: f$0or o in db.orders: o.total >= 0\n}");
    assert!(md.contains("quantifier"), "{md}");
}

#[test]
fn hover_members_and_binders() {
    let md = hover_md(SHOP, "invariants {\n    x: count(db.orders where .idem_$0key == \"k\") > 0\n}");
    assert!(md.contains("idem_key: string"), "{md}");
    let md = hover_md(PRICING, "laws for q$0: Pricer {\n    a: true\n}");
    assert!(md.contains("generated binder"), "{md}");
    let md = hover_md(SHOP, "invariants {\n    x: count(db.ord$0ers) > 0\n}");
    assert!(md.contains("table"), "{md}");
}

/// A `given` pattern binds its names for the whole entry, the property before it included
/// (decided 2026-12-12, Saleor's `selected … given f is Ids(ids)`).
#[test]
fn given_patterns_bind_for_the_whole_entry() {
    use assay_ide::hover::definition;
    let extra =
        "enum Filter { All, Ids(List<f64>) }\nlaws for f: Filter {\n    sel: len(i$0ds) >= 0 given f is Ids(ids)\n}";
    let md = hover_md(PRICING, extra);
    assert!(md.contains("ids: List<f64>"), "{md}");
    assert!(md.contains("`given … is …`"), "{md}");
    let (an, file, off) = setup(PRICING, extra);
    let text = an.file(file).text.clone();
    let defs = definition(&an, file, off);
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].1.start as usize, text.rfind("ids)").unwrap());
    // No diagnostics: `ids` is in scope before the `given` that binds it.
    let found: Vec<_> =
        assay_check::diagnostics::diagnostics(&an, file).into_iter().map(|d| (d.code, d.message)).collect();
    assert!(found.is_empty(), "{found:?}");
}

#[test]
fn hover_std_and_attributes() {
    let md = hover_md(PRICING, "laws for o: OptionSpec, m: Market {\n    a: incre$0asing(o.strike, m.spot)\n}");
    assert!(md.contains("does not decrease"), "{md}");
    let md = hover_md(SHOP, "interface Q {\n    @concur$0rency(shared)\n}");
    assert!(md.contains("linearizable"), "{md}");
}

#[test]
fn store_lists_declared_tables() {
    let (an, f, off) = setup(
        "package p\nstore db: postgres { frame Order { total: decimal } }",
        "invariants {\n    x: count(db.$0) > 0\n}",
    );
    let labels: Vec<String> = complete(&an, f, off).into_iter().map(|c| c.label).collect();
    assert!(labels.contains(&"Order".to_string()) && !labels.iter().any(|l| l == "…"), "{labels:?}");
}

#[test]
fn projects_follow_assay_toml() {
    use assay_check::project::Key;
    use assay_ide::Workspace;
    let root = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("run under cargo"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let mut ws = Workspace::new();
    // An example belongs to the examples project.
    let ex = root.join("examples/shop/checkout.assay");
    assert_eq!(ws.key_for(&ex), Key::Root(root.join("examples")));
    // A reject case is loose: kept only when asked (an open editor, or the CLI).
    let rej = root.join("tests/corpus/reject/unnamed_entry.assay");
    let text = std::fs::read_to_string(&rej).unwrap();
    assert!(ws.set_file(rej.clone(), text.clone(), false).is_none());
    let (proj, f) = ws.set_file(rej.clone(), text, true).unwrap();
    assert!(proj.root.is_none() && proj.an.file_ids() == vec![f]);
    ws.remove_file(&rej);
    assert!(ws.file(&rej).is_none());
}

#[test]
fn subsystem_members_link_through_use() {
    use assay_check::diagnostics::diagnostics;
    let mut an = Analysis::new();
    let sys = an.set_file(
        PathBuf::from("/t/system.assay"),
        "package app\nuse app::stock::stock\nsubsystem Core { stock, billing }\nsubsystem Bad { app::stock::Api }\n"
            .into(),
    );
    an.set_file(
        PathBuf::from("/t/stock.assay"),
        "package app::stock\ncomponent stock { effects none }\ninterface Api {}\ncomponent orphan {}\n".into(),
    );
    let text = an.file(sys).text.clone();
    let at = |word: &str| text.find(word).unwrap() + 1;
    // Imported: hover and go-to-definition reach the component.
    assert!(hover(&an, sys, at("stock, ")).unwrap().markdown.contains("component stock"));
    // Not declared: an error.
    assert!(hover(&an, sys, at("billing")).unwrap().markdown.contains("*not declared*"));
    let ds = diagnostics(&an, sys);
    assert!(ds.iter().any(|d| d.code == "N005" && d.message.contains("`billing`")));
    assert_eq!(ds.iter().filter(|d| d.code == "N005").count(), 1);
    // Something that isn't a component is an error.
    assert!(ds.iter().any(|d| d.code == "N004" && d.message.contains("an `interface`")));
    // Without the `use`, a declared component is not linked.
    let sys2 = an.set_file(PathBuf::from("/t/system.assay"), "package app\nsubsystem Core { stock }\n".into());
    assert!(diagnostics(&an, sys2).iter().any(|d| d.code == "N005"));
}

#[test]
fn use_paths_must_resolve() {
    use assay_check::diagnostics::diagnostics;
    let mut an = Analysis::new();
    an.set_file(PathBuf::from("/t/stock.assay"), "package app::stock\ncomponent stock {}\n".into());
    let f = an.set_file(
        PathBuf::from("/t/system.assay"),
        "package app\nuse app::stock::stokc\nuse app::stock::stock\nuse app::stock::*\nuse std::units\n".into(),
    );
    let bad: Vec<String> = diagnostics(&an, f).into_iter().filter(|d| d.code == "N001").map(|d| d.message).collect();
    assert_eq!(bad.len(), 1, "{bad:?}");
    assert!(bad[0].contains("app::stock::stokc"));
}

#[test]
fn folder_matches_package() {
    use assay_ide::Workspace;
    let dir = std::env::temp_dir().join(format!("assay-l005-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("inventory")).unwrap();
    std::fs::write(dir.join("assay.toml"), "name = \"p\"\nedition = \"0.1\"\n").unwrap();
    let mut ws = Workspace::new();
    let mut l005 = |rel: &str, pkg: &str| {
        let (proj, f) = ws.set_file(dir.join(rel), format!("package {pkg}\n"), false).unwrap();
        proj.diagnostics(f).iter().any(|d| d.code == "L005")
    };
    assert!(!l005("system.assay", "p"));
    assert!(!l005("api.assay", "p::api"));
    assert!(!l005("inventory/stock.assay", "p::inventory"));
    assert!(!l005("inventory/x.assay", "p::inventory::stock"));
    assert!(l005("inventory/y.assay", "p::commerce"));
    assert!(l005("z.assay", "p::a::b"));
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn packages_and_code_paths_navigate() {
    use assay_ide::hover::definition;
    let mut an = Analysis::new();
    let a = an.set_file(PathBuf::from("/t/a.assay"), "package app::shop\ncomponent plugins {}\n".into());
    an.set_file(PathBuf::from("/t/b.assay"), "package app::shop\nrecord R { x: u32 }\n".into());
    let sys = an.set_file(
        PathBuf::from("/t/system.assay"),
        "package app\nuse app::shop::plugins\nrules {\n    r: only_via(A, B, via: [plugins::manager])\n}\n".into(),
    );
    let text = an.file(sys).text.clone();
    // A package goes to every file that declares it.
    let defs = definition(&an, sys, text.find("shop").unwrap() + 1);
    assert_eq!(defs.len(), 2);
    // A path into the code goes to the component it starts in.
    let defs = definition(&an, sys, text.find("manager").unwrap() + 1);
    assert_eq!(defs.len(), 1);
    assert_eq!(defs[0].0, a);
    assert!(hover(&an, sys, text.find("manager").unwrap() + 1).unwrap().markdown.contains("*code path*"));
}

fn strict_codes(src: &str) -> Vec<(String, String)> {
    use assay_check::diagnostics::diagnostics;
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/s.assay"), src.into());
    diagnostics(&an, f)
        .into_iter()
        .filter(|d| d.severity <= assay_check::diagnostics::Severity::Warning)
        .map(|d| (d.code.to_string(), d.message))
        .collect()
}

#[test]
fn closed_spec_rules() {
    // Everything declared: clean. `id` is implicit, `token` is the declared key, `order` a row reference.
    let ok = "package app
type PaymentInput
store db: postgres {
    frame Checkout { token: id @key, total: decimal }
    frame Order    { checkout: Checkout, total: decimal }
}
component shop { effects db.write(Order, Checkout.total) }
interface Pay { fn pay(p: PaymentInput) -> Order }
invariants {
    totals: for o in db.Order: o.total == o.checkout.total
    ids:    count(db.Order where .id != o_id(1)) >= 0
}
";
    let errs = strict_codes(&ok.replace("o_id(1)", "\"x\""));
    assert!(errs.is_empty(), "{errs:?}");

    let bad = "package app
store db: postgres { frame Order { total: decimal } }
component shop { effects db.write(Stock) }
subsystem Core { shop, billing }
interface Pay { fn pay(p: PaymentInput) -> () }
surface api = \"schema.graphql\" {}
rules {
    seam: only_via(Core, Core, via: [ledger::post])
}
invariants {
    a: for o in db.Order: o.totl >= 0
    b: count(db.Stock) >= 0
}
";
    let errs = strict_codes(bad);
    let has = |code: &str, frag: &str| errs.iter().any(|(c, m)| c == code && m.contains(frag));
    assert!(has("N001", "no table `Stock`"), "{errs:?}");
    assert!(has("N005", "`billing` is not declared"), "{errs:?}");
    assert!(has("N001", "type `PaymentInput` is not declared"), "{errs:?}");
    assert!(has("S001", "belongs to the binding"), "{errs:?}");
    assert!(has("N001", "`ledger` is not declared"), "{errs:?}");
    assert!(has("N001", "no member `totl`"), "{errs:?}");
    assert!(has("N001", "no member `Stock`"), "{errs:?}");
}

#[test]
fn opaque_types_have_no_members() {
    let errs = strict_codes(
        "package app\ntype Blob\ninterface I { fn get() -> Blob }\nlaws for i: I { a: i.get().size == 1 }\n",
    );
    assert!(errs.iter().any(|(c, m)| c == "N001" && m.contains("declares none")), "{errs:?}");
}

#[test]
fn open_records_allow_draft_fields() {
    use assay_check::diagnostics::{diagnostics, Severity};
    let src = "package app
record Draft  { amount: decimal, .. }
record Closed { amount: decimal }
store db: postgres { frame Order { total: decimal, .. } }
interface I { fn d() -> Draft
    fn c() -> Closed }
laws for i: I {
    a: i.d().amount >= 0
    b: i.d().currency == \"GBP\"
    c: i.c().currency == \"GBP\"
    d: count(db.Order where .status == \"paid\") >= 0
}
";
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/d.assay"), src.into());
    let ds = diagnostics(&an, f);
    let at = |code: &str, frag: &str, sev: Severity| {
        ds.iter().any(|d| d.code == code && d.severity == sev && d.message.contains(frag))
    };
    // A draft's undeclared field is allowed, with a hint.
    assert!(at("N006", "`currency` isn't declared in `Draft`", Severity::Hint), "{ds:?}");
    assert!(at("N006", "`status`", Severity::Hint), "{ds:?}");
    // A closed record's undeclared field is an error.
    assert!(at("N001", "no member `currency`", Severity::Error), "{ds:?}");
    assert_eq!(ds.iter().filter(|d| d.severity == Severity::Error).count(), 1, "{ds:?}");
}

#[test]
fn views_are_checked_against_the_api() {
    use assay_check::diagnostics::diagnostics;
    let src = "package app
enum Permission { READ, WRITE, PAY }
enum State { New, Paid, Shipped, Closed }
machine State { New -> Paid | Closed
    Paid -> Shipped
    Shipped -> Closed }
store db: postgres { frame Order { status: State } }
interface Api @requires(WRITE) {
    fn close(o: Order) -> Order @to(Closed)
    fn pay(o: Order) -> Order @to(Paid)
}
interface PayApi @requires(PAY) { }
view Gated @requires(WRITE)   { uses Api }
view Open    { uses Api }
view Either @requires(READ || WRITE)  { param order: Order 
               fn refund() @calls(PayApi) @requires(PAY)
               fn close_it() @calls(Api.close) }
view Page @requires(WRITE) {
    param order: Order
    fn close() @calls(Api.close) @when(order.status != Closed)
    fn pay() @calls(Api.pay) @when(order.status == New)
}
";
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/v.assay"), src.into());
    let ds = diagnostics(&an, f);
    let msgs: Vec<String> = ds
        .iter()
        .filter(|d| d.code == "L006" || d.code == "L007" || d.severity == assay_check::diagnostics::Severity::Error)
        .map(|d| format!("{} {}", d.code, d.message))
        .collect();
    let has = |frag: &str| msgs.iter().any(|m| m.contains(frag));
    // An ungated view offering a gated API.
    assert!(has("L006 `Open` offers `Api`, which needs WRITE, but someone with no permissions"), "{msgs:?}");
    // An action under an "any of" gate: READ alone opens the view.
    assert!(
        has("L006 `close_it` calls `Api.close`, which needs WRITE, but it's offered to someone with only READ"),
        "{msgs:?}"
    );
    // Closed is reachable only from New and Shipped; Paid isn't.
    assert!(
        has("L007 `close` is offered in Paid, but the `State` machine has no transition from those to Closed"),
        "{msgs:?}"
    );
    // An action with no `@when` is offered in every state.
    assert!(has("L007 `close_it` is offered in Paid, Closed"), "{msgs:?}");
    // Passing cases: a gated view, a guarded action, a valid state condition.
    assert!(!has("`Gated`") && !has("`refund`") && !has("`pay`"), "{msgs:?}");
    assert_eq!(msgs.len(), 4, "{msgs:?}");
}

#[test]
fn view_state_rules() {
    use assay_check::diagnostics::diagnostics;
    let src = "package app
enum Permission { W }
enum Status { Draft, Open, Part, Done, Gone }
enum Ship { Done, Waiting }
machine Status { Draft -> Open
    Open -> Part | Done
    Part -> Part | Done }
machine Ship { Waiting -> Done }
store db: postgres {
    frame Order    { status: Status }
    frame Shipment { order: Order, status: Ship }
    frame Shop     { is_active: bool }
}
interface Api @requires(W) @from(Draft) {
    fn fulfil(o: Order) -> Order @to(Status::Done, Part)
    fn invoice(o: Order) -> Order @from(!Draft, !Gone)
    fn edit(o: Order) -> Order @from(Draft)
    fn approve(s: Shipment) -> Shipment @to(Ship::Done)
    fn activate(s: Shop) -> Shop @to(true)
    fn misplaced(o: Order) -> Order
}
view Page @requires(W) @when(order.status != Draft) {
    param order: Order
    param shipment: Shipment
    param shop: Shop
    fn fulfil() @calls(Api.fulfil) @when(order.status in [Open, Part, Gone])
    fn invoice() @calls(Api.invoice)
    fn edit() @calls(Api.edit)
    fn approve() @calls(Api.approve) @when(shipment.status == Waiting)
    fn activate() @calls(Api.activate) @when(!shop.is_active)
    fn reactivate() @calls(Api.activate) @when(shop.is_active)
}
";
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/s.assay"), src.into());
    let ds = diagnostics(&an, f);
    let msgs: Vec<String> = ds
        .iter()
        .filter(|d| d.code.starts_with('L') || d.code == "N007")
        .map(|d| format!("{} {}", d.code, d.message))
        .collect();
    let has = |frag: &str| msgs.iter().any(|m| m.contains(frag));
    // Several outcomes: only Open and Part reach both Done and Part. Draft is excluded by the view.
    assert!(
        has("L007 `fulfil` is offered in Gone, but the `Status` machine can't reach every one of Done, Part"),
        "{msgs:?}"
    );
    // `@from(!…)`: no `@when` means every state the view is shown in.
    assert!(has("L007 `invoice` is offered in Gone"), "{msgs:?}");
    assert!(
        has("L007 `edit` is offered in Open, Part, Done, Gone, but `Api.edit` is only allowed in Draft"),
        "{msgs:?}"
    );
    // `Done` is in both enums; `shipment.status` decides which one is meant.
    assert!(!has("`approve`"), "{msgs:?}");
    // A flag: opening an open shop is refused.
    assert!(!has("L007 `activate`"), "{msgs:?}");
    assert!(has("L007 `reactivate` is offered when the flag is true"), "{msgs:?}");
    // An operation's attribute written before the interface.
    assert!(has("N007 `@from` describes an operation or action (`fn`), not an `interface`"), "{msgs:?}");
    assert_eq!(msgs.len(), 5, "{msgs:?}");
}

#[test]
fn graphs_are_built_marked_and_deterministic() {
    use assay_graph::graph::{build, Mark, VIEWS};
    use assay_graph::render;
    let src = "package app
enum Permission { W }
enum Status { Open, Done, Gone }
machine Status { Open -> Done | Gone }
store db: postgres { frame Order { status: Status, phase: Phase } }
subsystem Top { web }
subsystem Bottom { core }
component web { provides Api effects db.write(Order) }
component core { uses Api }
rules { layering: layers(Top, Bottom) }
interface Api @requires(W) {
    fn finish(o: Order) -> Order @to(Done)
    fn chase(o: Order) -> Order @from(Late)
}
interface Loose { fn x() }
enum Phase { Early, Late }
view Page @requires(W) {
    param order: Order
    fn finish() @calls(Api.finish) @when(order.status != Done)
    fn chase() @calls(Api.chase) @when(order.phase == Late)
}
";
    let mut an = Analysis::new();
    an.set_file(PathBuf::from("/t/g.assay"), src.into());
    let gs = build(&an, VIEWS);
    let views: Vec<&str> = gs.iter().map(|g| g.view).collect();
    assert_eq!(views, ["interfaces", "structure", "machines", "machines", "layers", "matrix", "screens"]);
    let view = |v: &str| gs.iter().find(|g| g.view == v).unwrap();
    // The machine: Gone is terminal, and `finish` is offered there although only Open reaches Done.
    let m = view("machines");
    let gone = m.nodes.iter().find(|n| n.id == "Gone").unwrap();
    assert_eq!((gone.kind, gone.mark), ("terminal", Mark::Bad));
    assert!(m.findings.iter().any(|f| f.starts_with("✗ Page.finish") && f.contains("Gone")), "{:?}", m.findings);
    // Layers and matrix come from the spec alone: core (Bottom) uses Api, which web (Top) provides.
    let l = view("layers");
    assert!(
        l.edges.iter().any(|e| e.from == "Bottom" && e.to == "Top" && e.mark == Mark::Bad && e.weight == 1),
        "{:?}",
        l.edges
    );
    assert!(view("matrix").edges.iter().any(|e| e.from == "core" && e.to == "web" && e.mark == Mark::Bad));
    // Structure: the write is data ownership.
    assert!(view("structure")
        .edges
        .iter()
        .any(|e| e.from == "web" && e.to == "db" && e.kind == "writes" && e.label == "Order"));
    // Nothing declared is left out: an interface no component reaches is shown as not connected.
    assert!(view("structure").nodes.iter().any(|n| n.id == "Loose" && n.group.as_deref() == Some("Not connected")));
    // The interfaces table: what each one is, its operations, and who provides and uses it.
    let it = view("interfaces").table.as_ref().unwrap();
    let api = it.rows.iter().find(|r| r[0].text == "Api").unwrap();
    assert_eq!(
        (api[1].text.as_str(), api[2].text.as_str(), api[3].text.as_str()),
        ("finish(o) → Done\nchase(o) in Late", "web", "core, Page")
    );
    // The machine's grid: one row per action, a cell per state.
    let t = m.table.as_ref().unwrap();
    assert_eq!(t.head, ["Action", "Calls", "Open", "Done", "Gone"]);
    let cells: Vec<&str> = t.rows[0][2..].iter().map(|c| c.text.as_str()).collect();
    assert_eq!(cells, ["✓", "", "✗"]);
    // An enum with no machine still gets its actions drawn.
    assert!(gs
        .iter()
        .any(|g| g.title.starts_with("States of Phase") && g.table.as_ref().is_some_and(|t| t.rows.len() == 1)));
    // Every format renders, and rendering is deterministic.
    for g in &gs {
        for out in [render::text(g), render::dot(g), render::mermaid(g), render::svg(g, true)] {
            assert!(!out.is_empty());
        }
        assert_eq!(render::svg(g, true), render::svg(g, true));
    }
    let page = render::html("t", "i", &[], &[], &gs);
    // Each graph once, and drawn only where a drawing adds something: no screens drawing (its
    // table is clearer), no row of boxes for states without transitions.
    for g in &gs {
        assert_eq!(page.matches(&format!(">{}<", g.title)).count(), 1, "{}", g.title);
    }
    assert_eq!(page.matches("<svg").count(), 4);
    assert_eq!(build(&an, VIEWS).len(), gs.len());
}

#[test]
fn navigation_rules() {
    use assay_check::diagnostics::diagnostics;
    use assay_graph::graph::build;
    let src = "package app
enum Permission { ORDERS, STAFF, GIFTS, A, B }
enum Status { Draft, Open, Done }
store db: postgres {
    frame Order { status: Status }
    frame Line  { order: Order }
    frame Job   { ok: bool }
}
view Menu @entry {
    fn orders() @opens(Orders) @requires(ORDERS)
    fn staff() @opens(Staff) @requires(STAFF)
    fn catalog() @opens(Orders) @requires(ORDERS || GIFTS)
    fn both_a() @opens(Both) @requires(A)
    fn both_b() @opens(Both) @requires(B)
    fn jobs() @opens(Jobs)
}
view Orders @requires(ORDERS) {
    fn any_order(order: Order) @opens(Details)
    fn view_draft(order: Order) @opens(DraftPage) @when(order.status == Draft)
    fn view_order(order: Order) @opens(Details) @when(order.status != Draft)
    fn no_order() @opens(Details)
}
view Details @requires(ORDERS) @when(order.status != Draft) {
    param order: Order
    param line: Line
}
view DraftPage @requires(ORDERS) @when(order.status == Draft) {
    param order: Order
}
view Staff {}
view Both @requires(A || B) { }
view Jobs @lists(job) {
    param job: Job
}
view Lost @requires(ORDERS) { }
";
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/n.assay"), src.into());
    let ds = diagnostics(&an, f);
    let msgs: Vec<String> = ds
        .iter()
        .filter(|d| d.code.starts_with('L') || d.code.starts_with('N'))
        .map(|d| format!("{} {}", d.code, d.message))
        .collect();
    let has = |frag: &str| msgs.iter().any(|m| m.contains(frag));
    // Shown to people the target refuses.
    assert!(
        has("L008 `catalog` opens `Orders`, which needs ORDERS, but the link is shown to someone with only GIFTS"),
        "{msgs:?}"
    );
    // Hidden from people the target lets in; two links that cover the target together are fine.
    assert!(has("L009 `staff` shows the link to `Staff` only with STAFF"), "{msgs:?}");
    assert!(!has("`both_a`") && !has("`both_b`"), "{msgs:?}");
    // Followed in a state the target isn't shown in; the guarded links pass.
    assert!(has("L010 `any_order` can open `Details` in Draft"), "{msgs:?}");
    assert!(!has("`view_order`") && !has("`view_draft`"), "{msgs:?}");
    // The target's params: `line` comes with the order (a `Line` has `order: Order`), and a
    // listed param needs nothing.
    assert!(has("N008 `no_order` opens `Details` without its `order`"), "{msgs:?}");
    assert!(!has("without its `line`") && !has("`jobs`"), "{msgs:?}");
    // Reachable from an entry, or reported.
    assert!(has("L011 nothing opens `Lost`"), "{msgs:?}");
    assert!(!has("nothing opens `Details`") && !has("nothing opens `Menu`"), "{msgs:?}");
    // The graph: a sitemap from the entry, with the findings on its links.
    let g = build(&an, &["navigation"]).pop().unwrap();
    assert_eq!(g.nodes.iter().find(|n| n.id == "Menu").unwrap().kind, "entry");
    assert!(g
        .edges
        .iter()
        .any(|e| e.from == "Menu" && e.label == "catalog" && e.mark == assay_graph::graph::Mark::Bad));
    assert!(g.nodes.iter().any(|n| n.id == "Lost" && n.mark == assay_graph::graph::Mark::Bad));
    assert_eq!(g.table.as_ref().unwrap().rows.len(), 10);
}

#[test]
fn form_rules() {
    use assay_check::diagnostics::diagnostics;
    let src = "package app
enum Permission { ORDERS }
type Err
type Positive = decimal @where(self > 0)
store db: postgres {
    frame Order { note: string }
}
record RefundInput { amount: Positive, reason: string @where(len(self) <= 100), lines: List<string>, notify: Option<bool> }
interface Api @requires(ORDERS) {
    fn refund(order: Order, input: RefundInput) -> Result<Order, Err>
    fn rename(order: Order, name: string @where(len(self) <= 50)) -> Result<Order, Err>
    fn cancel(order: Order) -> Result<Order, Err>
    fn issue(input: CardInput) -> Result<Order, Err>
}
record Price { amount: Positive, currency: string }
record Owner { email: string }
record CardInput { balance: Price, note: Option<string>, owner: Option<Owner> }
view Cards {
    fn issue(amount: decimal, currency: string) @calls(Api.issue)
}
view Page @requires(ORDERS) {
    param order: Order
    fn good(amount: decimal @where(self >= 0.01), reason: string @where(len(self) <= 80), lines: List<string>) @calls(Api.refund)
    fn loose(amount: decimal @range(0..), reason: Option<string>, lines: List<string>, memo: string) @calls(Api.refund)
    fn short(amount: Positive, reason: string @where(len(self) <= 100)) @calls(Api.refund)
    fn typed(name: i64) @calls(Api.rename)
    fn long(name: string) @calls(Api.rename)
    fn cancel() @calls(Api.cancel)
}
view Bare {
    fn cancel() @calls(Api.cancel)
}
";
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/f.assay"), src.into());
    let ds = diagnostics(&an, f);
    let msgs: Vec<String> = ds.iter().map(|d| format!("{} {}", d.code, d.message)).collect();
    let has = |frag: &str| msgs.iter().any(|m| m.contains(frag));
    // A form within the operation's limits, with the order from the page and an optional input
    // left out, passes.
    assert!(!has("`good`"), "{msgs:?}");
    // Looser limits, an optional field for a required input, a field that fills nothing.
    assert!(has("L014 `loose` accepts `amount >= 0`, but `Api.refund` takes only `amount > 0`"), "{msgs:?}");
    assert!(
        has("L012 `loose` can be sent with `reason` left empty, but `Api.refund` requires `input.reason`"),
        "{msgs:?}"
    );
    assert!(
        has("L014 `loose` accepts any `len(reason)`, but `Api.refund` takes only `len(reason) <= 100`"),
        "{msgs:?}"
    );
    assert!(has("L013 `loose` collects `memo`, but `Api.refund` has no input for it"), "{msgs:?}");
    // A required input nobody supplies.
    assert!(has("N009 `short` sends `Api.refund` without `input.lines`"), "{msgs:?}");
    assert!(!has("without `input.notify`"), "{msgs:?}");
    // Type and limits of a plain input.
    assert!(has("T001 `typed` collects `name` as `i64`, but `name` takes `string`"), "{msgs:?}");
    assert!(has("L014 `long` accepts any `len(name)`, but `Api.rename` takes only `len(name) <= 50`"), "{msgs:?}");
    // The page supplies the order; without it, nothing does.
    assert_eq!(
        msgs.iter().filter(|m| m.contains("N009 `cancel` sends `Api.cancel` without `order`")).count(),
        1,
        "{msgs:?}"
    );
    // Records inside records are filled field by field; an optional one the form ignores is
    // left out whole.
    assert!(has("L014 `issue` accepts any `amount`, but `Api.issue` takes only `amount > 0`"), "{msgs:?}");
    assert!(!has("input.owner") && !has("input.balance.currency"), "{msgs:?}");
    // Hovering a field says what it fills.
    let off = src.find("fn short(amount").unwrap() + "fn short(".len() + 1;
    let md = hover(&an, f, off).map(|t| t.markdown).unwrap_or_default();
    assert!(md.contains("fills `input.amount: Positive (value > 0)` of `Api.refund`"), "{md}");
    let off = src.find("memo: string").unwrap() + 1;
    assert!(hover(&an, f, off).unwrap().markdown.contains("fills nothing"));
    // The graph: a row per input, red where a check fails.
    let g = assay_graph::graph::build(&an, &["forms"]).pop().unwrap();
    let t = g.table.unwrap();
    assert!(t.rows.iter().any(|r| r[2].text == "`input.lines: List<string>`"
        && r[3].text == "nothing"
        && r[3].mark == assay_graph::graph::Mark::Bad));
    assert!(t.rows.iter().any(|r| r[2].text == "`order: Order`" && r[3].text == "the page's `order`"));
}

#[test]
fn free_form_and_attributes_after_what_they_describe() {
    use assay_check::analysis::ItemId;
    use assay_check::diagnostics::diagnostics;
    use assay_syntax::ast::{ItemKind, Member};
    // Layout means nothing: two members on a line, a signature over three, no separators.
    let src = "package app enum Permission { A, B }
/// The page.
view Page @requires(A) @when(true) { param n: u32 @range(1..)
    /// Its attributes, over lines: still the `fn`'s.
    fn act()
        @calls(Api.op)
        @requires(B) fn other() @calls(Api.op)
}
interface Api @requires(A) { fn op() -> u32 { effects none } effects net }
store db: postgres { frame Row @grain(id) { id: id @key, name: string } }
@requires(A) view Before {}
view Old { fn f() { @calls(Api.op) } }
view Semi { uses Api; param x: u32 }
invariants { open_range: x in 0.. next: true }
view Gate { fn g() @entry }
view Habit { param p: u32 @calls(Api.op) fn x() }
";
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/a.assay"), src.into());
    let file = &an.file(f).parse.file;
    let page = &file.items[1];
    assert_eq!(page.attrs.iter().map(|a| a.name.text.as_str()).collect::<Vec<_>>(), ["requires", "when"]);
    assert_eq!(page.doc.as_deref(), Some("The page."));
    let ItemKind::Iface { members, .. } = &page.kind else { panic!() };
    let Member::Param { ty, .. } = &members[0] else { panic!() };
    assert_eq!(ty.attrs[0].name.text, "range");
    let Member::Fn(act) = &members[1] else { panic!() };
    assert_eq!(act.attrs.iter().map(|a| a.name.text.as_str()).collect::<Vec<_>>(), ["calls", "requires"]);
    assert!(act.doc.as_deref().unwrap_or("").starts_with("Its attributes"));
    assert!(matches!(&members[2], Member::Fn(o) if o.name.text == "other"));
    // A `fn`'s braces hold its own effects; `effects` in the body is the interface's.
    let ItemKind::Iface { members, .. } = &file.items[2].kind else { panic!() };
    assert!(matches!(&members[0], Member::Fn(op) if op.effects.as_ref().is_some_and(|e| e.none)));
    assert!(matches!(&members[1], Member::Effects(e) if !e.none));
    let ItemKind::Store { frames, .. } = &file.items[3].kind else { panic!() };
    assert_eq!(frames[0].attrs[0].name.text, "grain");
    assert_eq!(frames[0].fields.len(), 2);
    let ctx = assay_check::views::view_context(&an, f, ItemId { file: f, idx: 1 });
    assert_eq!(ctx.gate.unwrap().display(), "A");
    let msgs: Vec<String> = diagnostics(&an, f).iter().map(|d| format!("{} {}", d.code, d.message)).collect();
    let has = |m: &str| msgs.iter().any(|x| x.starts_with(m));
    // Attributes in front of something, or in a `fn`'s braces, `;`, and an open range outside
    // brackets are refused, saying what to write instead.
    assert!(has("S001 an attribute goes after what it describes, not in front of it"), "{msgs:?}");
    assert!(has("S001 expected `}` (a `fn`'s braces hold only its `effects`)"), "{msgs:?}");
    assert!(has("S001 Assay has no `;`"), "{msgs:?}");
    assert!(has("S001 a range with no upper bound goes in brackets"), "{msgs:?}");
    // An attribute after something it doesn't describe.
    assert!(
        has("N007 `@entry` describes a `view`, not an operation or action (`fn`): write it after the `view`'s name"),
        "{msgs:?}"
    );
    // Written in front of a `fn`, an attribute attaches to the type before it, and is caught.
    assert!(has("N007 `@calls` describes an operation or action (`fn`), not a type: an attribute attaches to what comes before it"), "{msgs:?}");
}

/// Loads files, in order, and draws one package of them.
fn contracts(files: &[(&str, &str)], package: &str) -> assay_graph::contract_map::ContractMap {
    let mut an = Analysis::new();
    let ids: Vec<FileId> = files.iter().map(|(p, t)| an.set_file(PathBuf::from(p), t.to_string())).collect();
    let diags: Vec<_> =
        ids.iter().flat_map(|f| assay_check::diagnostics::diagnostics(&an, *f).into_iter().map(|d| (*f, d))).collect();
    assay_graph::contract_map::contract_map(&an, package, &diags)
}

/// `from kind to (label)` for each line of a map.
fn lines(m: &assay_graph::contract_map::ContractMap) -> Vec<String> {
    m.links
        .iter()
        .map(|l| {
            format!(
                "{} {:?} {} ({})",
                l.from_row.as_ref().unwrap_or(&l.from),
                l.kind,
                l.to_row.as_ref().unwrap_or(&l.to),
                l.label
            )
        })
        .collect()
}

#[test]
fn contract_map_of_the_shop() {
    use assay_graph::contract_map::{svg, text, CKind};
    let m = contracts(&[("/t/shop.assay", SHOP)], "examples::shop");
    // Contracts, who does the work and what it touches: no records, enums or units.
    let nodes: Vec<(&str, Option<&str>, usize)> =
        m.nodes.iter().map(|n| (n.label.as_str(), n.inside.as_deref(), n.col)).collect();
    assert_eq!(
        nodes,
        [
            ("db", None, 2),
            ("Payments", None, 2),
            ("Mailer", None, 2),
            ("Checkout", None, 1),
            ("Api", None, 0),
            ("Shop", Some("interface Checkout"), 1),
            ("Relay", None, 1)
        ]
    );
    assert_eq!(m.nodes[1].kind, CKind::External);
    // A request's path, a prohibition, and an invariant that ties two things together.
    assert_eq!(
        lines(&m),
        [
            "component Api Calls interface Checkout (place)",
            "component Shop Calls external Payments (charge)",
            "component Shop Writes store db (orders, stock, outbox)",
            "component Relay Calls external Mailer (send)",
            "component Relay Writes store db/outbox (outbox.sent)",
            "component Api Never store db (api_via_shop)",
            "store db/orders Check external Payments/charge (charged)",
        ]
    );
    let promise =
        |name: &str| m.promises.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no promise {name}"));
    // A law over a component belongs to the contract whose operation it calls.
    assert_eq!(promise("idempotent").anchors[0].node, "interface Checkout");
    assert_eq!(promise("idempotent").binds, ["component Shop"]);
    assert_eq!(promise("idempotent").under.as_deref(), Some("faults(Payments, Mailer), crash"));
    assert_eq!(promise("place_p99").anchors[0].row.as_deref(), Some("interface Checkout/place"));
    // It ranges over orders, but what it claims is about the outbox.
    assert_eq!(
        promise("notified").anchors.iter().map(|a| a.row.as_deref()).collect::<Vec<_>>(),
        [Some("store db/outbox")]
    );
    // The machine is on the table whose column it's for.
    assert_eq!(m.nodes[0].rows[0].machine, ["Pending -> Paid | Cancelled", "Paid -> Shipped | Cancelled"]);
    let t = text(&m);
    for fact in [
        "✕ never db (api_via_shop)",
        "provided by: Shop",
        "outbox   [notified]",
        "⋯ charged: db.orders — Payments.charge",
        "→ writes db: outbox.sent",
        "open: Partial stock",
    ] {
        assert!(t.contains(fact), "no `{fact}` in\n{t}");
    }
    // The same spec gives the same picture, and neither says which file anything is in.
    let again = contracts(&[("/t/shop.assay", SHOP)], "examples::shop");
    assert_eq!((t.clone(), svg(&m, true)), (text(&again), svg(&again, true)));
    assert!(!t.contains(".assay") && !svg(&m, true).contains(".assay"));
    assert!(m.findings.is_empty());
}

#[test]
fn contract_map_shows_which_provider_each_promise_binds() {
    use assay_graph::contract_map::text;
    let m = contracts(&[("/t/options.assay", PRICING)], "examples::pricing::options");
    assert_eq!(
        m.nodes.iter().map(|n| n.label.as_str()).collect::<Vec<_>>(),
        ["Pricer", "BlackScholes", "Binomial", "MonteCarlo"]
    );
    // Two providers are checked against the third; nothing else is a line.
    assert_eq!(
        lines(&m),
        [
            "component Binomial Check component BlackScholes (matches_closed_form)",
            "component MonteCarlo Check component BlackScholes (within_3_stderr)"
        ]
    );
    assert_eq!(
        m.links.iter().map(|l| l.detail.as_deref().unwrap_or("")).collect::<Vec<_>>(),
        ["rel(5e-3), abs(2e-3)", "stderr: 3, abs(1e-3)"]
    );
    let table = &m.tables[0];
    assert_eq!(
        (m.tables.len(), table.title.as_str(), table.providers.len(), table.rows.len()),
        (1, "Pricer promises", 3, 15)
    );
    let binds = |name: &str| -> Vec<bool> {
        let p = m.promises.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no promise {name}"));
        assert_eq!(p.anchors[0].node, "interface Pricer", "{name}");
        table.providers.iter().map(|c| p.binds.contains(c)).collect()
    };
    // `except { MonteCarlo }` on the binder; a law over the interface; one that names a provider.
    assert_eq!(binds("bounds"), [true, true, false]);
    assert_eq!(binds("expired"), [true, true, true]);
    assert_eq!(binds("delta"), [true, false, false]);
    assert_eq!(binds("half_order"), [false, false, true]);
    // A chip sits on the provider it binds when that's one of several, and in the SVG inside
    // its box; one that leaves some out is dashed on the contract.
    let svg = assay_graph::contract_map::svg(&m, true);
    let inside = |id: &str| {
        let i = svg.find(&format!("data-id=\"{id}\"")).unwrap();
        let rest = &svg[i + 10..];
        rest[..rest.find("data-id=").unwrap_or(rest.find("fg-e").unwrap())].to_string()
    };
    let chip = |name: &str| format!("data-p=\"{}\"", m.promises.iter().position(|p| p.name == name).unwrap());
    assert!(
        inside("component BlackScholes").contains(&chip("delta"))
            && inside("component Binomial").contains(&chip("first_order"))
    );
    assert!(!inside("component BlackScholes").contains(&chip("bounds")));
    assert_eq!(
        svg.matches("class=\"a-promise part\"").count(),
        6 + 1,
        "six laws leave MonteCarlo out, and the key says what that means"
    );
    // What an operation returns is on its row.
    assert_eq!(m.nodes[0].rows[0].gives.as_deref(), Some("Price or PricingError"));
    let t = text(&m);
    assert!(t.contains("Binomial checked against BlackScholes: matches_closed_form, rel(5e-3), abs(2e-3)"), "{t}");
    assert!(t.contains("provided by: BlackScholes, Binomial (steps), MonteCarlo (paths, seed)"), "{t}");
    assert!(t.contains("where o.expiry >= 0.1 && m.vol >= 0.01") && t.contains("given o.expiry = 0"), "{t}");
}

#[test]
fn contract_map_rules_for_what_sits_where() {
    use assay_graph::contract_map::LinkKind;
    let m = contracts(
        &[(
            "/t/a.assay",
            "package a
store db: postgres { frame t { id: id @key, n: i64 } frame u { id: id @key, t: id } }
interface Read { fn get(k: id) -> i64 }
interface Write { fn put(k: id, n: i64) }
component Disk { provides Read, Write effects db.write(t) }
component Memory { provides Read }
component Cache { provides Read uses Read }
laws for r: Read, k: id {
    same: r.get(k) == r.get(k)
    warm: r.get(k) >= 0 except { Memory } because \"starts empty\"
    let v = r.get(k)
    via_let: v == v
}
laws for k: id {
    let d = Disk.get(k)
    through_let: d >= 0
}
rules {
    one_writer: only_via(Memory, db, via: [Disk])
    clean: not_inside(net, scope: lock)
}
invariants {
    /// Every t has a u. The rest isn't shown.
    paired: for x in db.t: count(db.u where .t == x.id) == 1
    both: for x in db.t: x.n == count(db.u where .t == x.id)
    sums: 1 + 1 == 2
}
machine Phase { Off -> On }
enum Phase { Off, On }
",
        )],
        "a",
    );
    let promise = |name: &str| {
        m.promises.iter().find(|p| p.name == name).unwrap_or_else(|| panic!("no promise {name}: {:?}", m.notes))
    };
    let node = |label: &str| m.nodes.iter().find(|n| n.label == label).unwrap();
    // A component that provides two contracts sits in the first, with a line to the other.
    assert_eq!(node("Disk").inside.as_deref(), Some("interface Read"));
    assert!(m
        .links
        .iter()
        .any(|l| l.kind == LinkKind::Provides && l.from == "component Disk" && l.to == "interface Write"));
    assert_eq!(m.tables.iter().find(|t| t.node == "interface Read").unwrap().providers.len(), 3);
    // `except` on an entry, and a subject reached through a `let`.
    assert_eq!(promise("same").binds, ["component Disk", "component Memory", "component Cache"]);
    assert_eq!(promise("warm").binds, ["component Disk", "component Cache"]);
    assert_eq!(promise("through_let").binds, ["component Disk"]);
    assert_eq!(promise("through_let").anchors[0].node, "interface Read");
    // A provider that uses its own contract (a cache) is a loop, not an endless one.
    assert!(m
        .links
        .iter()
        .any(|l| l.kind == LinkKind::Calls && l.from == "component Cache" && l.to == "interface Read"));
    // A rule that isn't `never_uses` sits on what it names.
    assert_eq!(promise("one_writer").anchors.len(), 3);
    // The claim is about what's counted, unless the row it ranges over is compared too.
    let rows = |name: &str| promise(name).anchors.iter().filter_map(|a| a.row.clone()).collect::<Vec<_>>();
    assert_eq!(rows("paired"), ["store db/u"]);
    assert_eq!(rows("both"), ["store db/t", "store db/u"]);
    assert_eq!(promise("paired").says, "Every t has a u");
    // What names nothing that's drawn is a note, so it's never lost.
    let notes: Vec<String> = m.notes.iter().map(|n| format!("{} {}", n.kind, n.text)).collect();
    assert_eq!(
        notes,
        ["invariant sums: 1 + 1 == 2", "machine Phase: Off -> On", "rule clean: not_inside(net, scope: lock)"]
    );
    let svg = assay_graph::contract_map::svg(&m, true);
    assert!(!svg.contains("NaN") && !svg.contains("inf"));
}

#[test]
fn contract_map_reaches_into_other_packages() {
    let files = [
        ("/t/shop.assay", "package app::shop\nuse app::data::db\nuse app::pay::Pay\ninterface Checkout { fn place(n: id) }\ncomponent Shop { provides Checkout uses Pay effects db.write(orders) }\n"),
        ("/t/data.assay", "package app::data\nstore db: postgres { frame orders { id: id @key } frame other { id: id @key } }\n"),
        ("/t/pay.assay", "package app::pay\nuse app::shop::Checkout\ninterface Pay { fn charge(n: id) }\ncomponent Card { provides Pay }\ncomponent Fake { provides Checkout }\n"),
    ];
    let m = contracts(&files, "app::shop");
    let node = |label: &str| m.nodes.iter().find(|n| n.label == label).unwrap_or_else(|| panic!("no node {label}"));
    // Reached: drawn plain, with its package and only the rows reached.
    assert_eq!(node("db").package.as_deref(), Some("app::data"));
    assert_eq!(node("db").rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["orders"]);
    assert_eq!(node("Pay").package.as_deref(), Some("app::pay"));
    assert!(node("Pay").rows.is_empty() && !m.nodes.iter().any(|n| n.label == "Card"));
    // Who answers for a contract of this package is shown wherever it is.
    assert_eq!(
        (node("Fake").inside.as_deref(), node("Fake").package.as_deref()),
        (Some("interface Checkout"), Some("app::pay"))
    );
    // From the other side: a contract of another package that something here provides.
    let pay = contracts(&files, "app::pay");
    let checkout = pay.nodes.iter().find(|n| n.label == "Checkout").expect("the contract Fake provides");
    assert_eq!(checkout.rows.len(), 1);
    assert!(!pay.nodes.iter().any(|n| n.label == "Shop"));
    assert!(!contracts(&files, "app::data").nodes.iter().any(|n| n.label == "Shop"));
}

#[test]
fn contract_map_draws_who_calls_from_other_packages() {
    use assay_graph::contract_map::{text, CKind};
    let files = [
        ("/t/data.assay", "package app::data\nstore db: postgres { frame orders { id: id @key } frame stock { id: id @key } frame log { id: id @key } }\ninterface Audit { fn note(n: id) }\n"),
        ("/t/shop.assay", "package app::shop\nuse app::data::{db, Audit}\ncomponent Shop { uses Audit effects db.write(orders, stock) }\ncomponent Till { uses Audit }\ninvariants { some: count(db.stock) > 0 }\n"),
        ("/t/stock.assay", "package app::stock\nuse app::data::db\ncomponent Counter { effects db.write(stock) }\n"),
    ];
    let data = contracts(&files, "app::data");
    // One box a package, saying what in it calls, with a line to each thing used.
    let boxes: Vec<(&str, &str)> = data
        .nodes
        .iter()
        .filter(|n| n.kind == CKind::Package)
        .map(|n| (n.label.as_str(), n.note[1].as_str()))
        .collect();
    assert_eq!(boxes, [("app::shop", "Shop, Till"), ("app::stock", "Counter")]);
    assert_eq!(
        lines(&data),
        [
            "package app::shop Calls interface Audit (note)",
            "package app::shop Writes store db (orders, stock)",
            "package app::stock Writes store db/stock (stock)"
        ]
    );
    assert!(data.nodes.iter().all(|n| (n.col == 0) == (n.kind == CKind::Package)));
    // A table more than one writes says so, from each side.
    let writers = |m: &assay_graph::contract_map::ContractMap, row: &str| -> Vec<String> {
        let db = m.nodes.iter().find(|n| n.label == "db").unwrap();
        db.rows
            .iter()
            .find(|r| r.name == row)
            .unwrap()
            .writers
            .iter()
            .map(|w| format!("{} {}", w.package, w.names.join(", ")))
            .collect()
    };
    assert_eq!(writers(&data, "stock"), ["app::shop Shop", "app::stock Counter"]);
    assert!(writers(&data, "orders").is_empty() && writers(&data, "log").is_empty());
    let shop = contracts(&files, "app::shop");
    assert_eq!(writers(&shop, "stock"), ["app::stock Counter"]);
    assert!(text(&shop).contains("also written by app::stock (Counter)"), "{}", text(&shop));
    // Who calls Audit is no business of the packages that don't declare it.
    assert!(!shop.nodes.iter().any(|n| n.kind == CKind::Package));

    // Past a dozen lines, there's one to each contract, and it says what's called.
    let ops: String = (0..14).map(|i| format!("    fn op{i}()\n")).collect();
    let acts: String = (0..14).map(|i| format!("    fn act{i}() @calls(Api.op{i})\n")).collect();
    let many = contracts(
        &[
            ("/t/a.assay", &format!("package a\ninterface Api {{\n{ops}}}\n")),
            ("/t/b.assay", &format!("package b\nuse a::Api\nview V @entry {{\n{acts}}}\n")),
        ],
        "a",
    );
    assert_eq!(many.links.len(), 1);
    assert!(many.links[0].to_row.is_none() && many.links[0].detail.as_deref().unwrap().starts_with("op0, op1, op2"));
}

#[test]
fn contract_map_lists_what_says_nothing_and_checks_against_a_model() {
    use assay_graph::contract_map::{text, LinkKind};
    let m = contracts(
        &[(
            "/t/a.assay",
            "package a
component Idle {}
component Busy { uses Stock }
type Short
record Row { n: i64 }
interface Stock @concurrency(shared, linearizable: Simple) {
    fn take(n: u32) -> Result<(), Short>
    fn peek() -> Option<List<Row>>
    fn both() -> (u32, Row)
    fn drop()
}
component Simple { provides Stock }
component Sharded { provides Stock }
",
        )],
        "a",
    );
    let quiet: Vec<&str> = m.nodes.iter().filter(|n| n.quiet).map(|n| n.label.as_str()).collect();
    assert_eq!(quiet, ["Idle"]);
    assert!(text(&m).contains("No links or promises: Idle\n"));
    // The sequential model is what the others are checked against, as `reference(…)` is.
    let checks: Vec<String> = m
        .links
        .iter()
        .filter(|l| l.kind == LinkKind::Check)
        .map(|l| format!("{} {} {}", l.from, l.to, l.label))
        .collect();
    assert_eq!(checks, ["component Sharded component Simple linearizable"]);
    assert!(text(&m).contains("Sharded checked against Simple: linearizable"));
    let gives: Vec<Option<&str>> =
        m.nodes.iter().find(|n| n.label == "Stock").unwrap().rows.iter().map(|r| r.gives.as_deref()).collect();
    assert_eq!(gives, [Some("ok or Short"), Some("List<Row> or none"), Some("(u32, Row)"), None]);
}

#[test]
fn contract_map_draws_a_sketch_and_counts_a_long_machine() {
    use assay_graph::contract_map::{svg, text, CKind};
    let m = contracts(
        &[(
            "/t/a.assay",
            "package a
store db: postgres { frame t { id: id @key, s: Phase } }
enum Phase { A, B, C, D, E }
machine Phase for db.t.s { A -> B B -> C C -> D D -> E }
sketch \"points\" {
    goal: \"Award points\"
    fn points_for(n: u32) -> u32
    effects db.write(t)
    zero: points_for(0) == 0
    laws for n: u32 { grows: points_for(n) >= 0 }
    skip: [\"expiry\", \"refunds\"]
    open \"Cap?\"
}
",
        )],
        "a",
    );
    let s = m.nodes.iter().find(|n| n.kind == CKind::Sketch).expect("a box for the sketch");
    assert_eq!(
        (s.label.as_str(), s.note.as_slice(), s.rows[0].text.as_str()),
        ("points", ["Award points".to_string()].as_slice(), "points_for(n)")
    );
    assert_eq!(m.promises.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["zero", "grows"]);
    assert_eq!(
        m.notes.iter().map(|n| format!("{} {}", n.kind, n.text)).collect::<Vec<_>>(),
        ["skip expiry, refunds", "open Cap?"]
    );
    assert_eq!(lines(&m), ["sketch points Writes store db/t (t)"]);
    // The text has every transition; the drawing counts the states, and an editor draws it.
    let drawn = svg(&m, true);
    assert!(text(&m).contains("A -> B; B -> C; C -> D; D -> E"));
    assert!(drawn.contains(">Phase: 5 states<") && !drawn.contains(">A -&gt; B<"));
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/b.assay"), "package b\nenum P { A, B }\nmachine P { A -> B }\nmachine Gone { A -> B }\nenum Q { C, D }\nmachine Q { C -> D }\n".into());
    let names = |idx| assay_graph::graph::machine(&an, assay_check::analysis::ItemId { file: f, idx }).map(|g| g.name);
    assert_eq!((names(1).as_deref(), names(2), names(4).as_deref()), (Some("P"), None, Some("Q")));
}

#[test]
fn system_map_stacks_the_layers() {
    use assay_graph::contract_map::{svg, text, ContractMap};
    use assay_graph::graph::Mark;
    use assay_graph::system_map::system_map;
    let draw = |files: &[(&str, &str)]| -> Option<ContractMap> {
        let mut an = Analysis::new();
        for (p, t) in files {
            an.set_file(PathBuf::from(p), t.to_string());
        }
        system_map(&an, &[])
    };
    let files = [
        ("/t/root.assay", "package app\nuse app::web::Web\nuse app::core::Core\nstore db: postgres { frame t { id: id @key } frame u { id: id @key } }\nexternal Mail { fn send(n: id) }\nrules {\n    order: layers(Web, Core)\n    seam: only_via(Web, Core, via: [plug])\n    hands_off: never_uses(Web, db)\n    other: not_inside(net, scope: lock)\n}\n"),
        ("/t/web.assay", "package app::web\nuse app::core::Orders\nsubsystem Web { site }\ninterface Export { fn run() }\ncomponent site { uses Orders }\n"),
        ("/t/core.assay", "package app::core\nuse app::{db, Mail}\nuse app::web::Export\nsubsystem Core { orders, csv }\ninterface Orders { fn place(n: id) }\ncomponent orders { provides Orders effects db.write(t), net(Mail) }\ncomponent csv { provides Export }\nlaws for o: Orders, n: id { twice: idempotent(o.place(n)) }\n"),
        ("/t/ui.assay", "package app::ui\nuse app::web::Export\nuse app::db\nview Page @entry { fn go() @calls(Export.run) effects db.write(t) }\n"),
    ];
    let m = draw(&files).expect("a system map");
    let at = |id: &str| m.node(id).unwrap_or_else(|| panic!("no {id}"));
    // Users, the layers in order, then what they stand on.
    assert_eq!(
        ["package app::ui", "subsystem Web", "subsystem Core", "store app::db", "external app::Mail"]
            .map(|id| at(id).col),
        [0, 1, 1, 2, 2]
    );
    assert_eq!((at("subsystem Web").note[0].as_str(), at("subsystem Core").note[0].as_str()), ("layer 1", "layer 2"));
    assert_eq!(at("subsystem Core").note[1..], ["orders, csv", "1 contract: Orders", "1 promise"]);
    assert_eq!(at("subsystem Core").stands_for.as_deref(), Some("app::core"));
    let mut found = lines(&m);
    found.sort();
    assert_eq!(
        found,
        [
            "package app::ui Calls subsystem Web (Export)",
            "package app::ui Writes store app::db (t)",
            "subsystem Core Calls external app::Mail ()",
            "subsystem Core Provides subsystem Web (Export)",
            "subsystem Core Writes store app::db (t)",
            "subsystem Web Calls subsystem Core (Orders)",
            "subsystem Web Never store app::db (hands_off)",
            "subsystem Web Via subsystem Core (seam)",
        ]
    );
    // Against the layers: red, and said.
    assert_eq!(
        m.links.iter().filter(|l| l.mark == Mark::Bad).map(|l| l.label.as_str()).collect::<Vec<_>>(),
        ["Export"]
    );
    assert_eq!(m.findings, ["✗ Core → Web, up a layer: csv provides Export, which Web declares"]);
    // The table two of them write is the one shown.
    assert_eq!(at("store app::db").rows.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["t"]);
    // A rule about no subsystem is for its package's map.
    assert!(!m.promises.iter().any(|p| p.name == "other") && m.notes[0].text.starts_with("order: layers"));
    let again = draw(&files).unwrap();
    assert_eq!((text(&m), svg(&m, true)), (text(&again), svg(&again, true)));
    assert!(!svg(&m, true).contains("NaN"));
    // Packages that don't touch are separate pictures.
    assert!(draw(&[
        ("/t/a.assay", "package a\ninterface A { fn f() }\n"),
        ("/t/b.assay", "package b\ninterface B { fn f() }\n")
    ])
    .is_none());
    assert!(draw(&files[1..2]).is_none());
}

#[test]
fn contract_map_ignores_files() {
    use assay_graph::contract_map::text;
    let whole = text(&contracts(&[("/t/a.assay", SHOP)], "examples::shop"));
    // The same package over two files, split anywhere between two items.
    let head = "package examples::shop\n";
    for at in ["component Api", "rules {", "invariants {"] {
        let i = SHOP.find(at).unwrap();
        let split = [("/t/a.assay", SHOP[..i].to_string()), ("/t/b.assay", format!("{head}{}", &SHOP[i..]))];
        let split: Vec<(&str, &str)> = split.iter().map(|(p, t)| (*p, t.as_str())).collect();
        assert_eq!(text(&contracts(&split, "examples::shop")), whole, "split at `{at}`");
    }
    // Moved out of order, things are listed in another order, but say the same.
    let (i, j) = (SHOP.find("component Relay").unwrap(), SHOP.find("rules {").unwrap());
    let rest = format!("{}{}", &SHOP[..i], &SHOP[j..]);
    let moved =
        text(&contracts(&[("/t/z.assay", &rest), ("/t/a.assay", &format!("{head}{}", &SHOP[i..j]))], "examples::shop"));
    let sorted = |t: &str| {
        let mut v: Vec<String> = t.lines().map(str::to_string).collect();
        v.sort();
        v
    };
    assert_eq!(sorted(&moved), sorted(&whole));
}

#[test]
fn contract_map_marks_only_what_is_reported() {
    use assay_graph::graph::Mark;
    let m = contracts(&[("/t/a.assay", "package a\nstore db: postgres { frame t { n: i64 } }\ncomponent Fine {}\ninvariants {\n    ok: count(db.t) > 0\n    x: count(db.t where .gone == 1) > 0\n}\n")], "a");
    let promise = |n: &str| m.promises.iter().find(|p| p.name == n).unwrap().mark;
    assert_eq!((promise("ok"), promise("x")), (Mark::Plain, Mark::Bad));
    assert!(m.nodes.iter().all(|n| n.mark == Mark::Plain));
    // A finding is told by what it's in, not where it's written.
    assert_eq!(m.findings.len(), 1, "{:?}", m.findings);
    assert!(m.findings[0].starts_with("✗ x: N001"), "{:?}", m.findings);
}

#[test]
fn contract_map_draws_a_screen_flow() {
    use assay_graph::contract_map::text;
    let m = contracts(
        &[
            (
                "/t/api.assay",
                "package app::api
enum Status { Open, Done }
machine Status { Open -> Done }
record Order { status: Status }
interface OrderApi {
    fn finish(o: Order) -> Order @to(Done)
    fn reopen(o: Order) -> Order
}
",
            ),
            (
                "/t/screens.assay",
                "package app::screens
use app::api::*
view List @entry {
    fn open_order(order: Order) @opens(Details)
}
view Details {
    param order: Order
    fn finish() @calls(OrderApi.finish) @when(order.status == Open)
    fn edit() @opens(Edit)
}
view Edit { param order: Order }
",
            ),
        ],
        "app::screens",
    );
    // Each action is a row, its line going to the screen it opens or the operation it calls.
    assert_eq!(
        lines(&m),
        [
            "view List/open_order Opens view Details ()",
            "view Details/finish Calls interface app::api::OrderApi/finish (finish)",
            "view Details/edit Opens view Edit ()",
        ]
    );
    let api = m.nodes.iter().find(|n| n.label == "OrderApi").unwrap();
    assert_eq!(
        api.rows.iter().map(|r| r.text.as_str()).collect::<Vec<_>>(),
        ["finish(o) → Done"],
        "only what's called"
    );
    // A column per step from the way in, then what the screens call.
    let col = |label: &str| m.nodes.iter().find(|n| n.label == label).unwrap().col;
    assert_eq!((col("List"), col("Details"), col("Edit"), col("OrderApi")), (0, 1, 2, 3));
    // Where a row leads is written on it: its line is there for an editor to show.
    assert_eq!(m.nodes[0].rows[0].opens.as_deref(), Some("Details"));
    let svg = assay_graph::contract_map::svg(&m, true);
    assert!(svg.contains("→ Details") && svg.contains(".a-e.nav{display:none}"));
    let t = text(&m);
    assert!(t.contains("finish() [order.status == Open]\n      → calls OrderApi.finish"), "{t}");
}

/// `Name depth < View.action` for each view of a map, in the order declared.
fn views(m: &assay_graph::contract_map::ContractMap) -> Vec<String> {
    m.nodes
        .iter()
        .filter(|n| n.kind == assay_graph::contract_map::CKind::View)
        .map(|n| {
            let by = n
                .opened_by
                .as_ref()
                .map(|a| {
                    format!(" < {}", a.row.as_ref().unwrap_or(&a.node).trim_start_matches("view ").replace('/', "."))
                })
                .unwrap_or_default();
            format!("{} {}{by}", n.label, n.depth.map_or("-".into(), |d| d.to_string()))
        })
        .collect()
}

/// An API of `n` contracts, and a package with a screen for each.
fn screens_over(n: usize, more: &str) -> assay_graph::contract_map::ContractMap {
    let api: String = (0..n)
        .map(|i| format!("interface Api{i} @requires(P{i} || Q || R) {{ fn go(n: u32) -> u32\n fn other() -> u32 }}\n"))
        .collect();
    let screens: String = (0..n).map(|i| format!("view Screen{i} {{ fn act() @calls(Api{i}.go) }}\n")).collect();
    contracts(
        &[
            ("/t/api.assay", &format!("package app::api\n{api}")),
            ("/t/ui.assay", &format!("package app::ui\nuse app::api::*\n{screens}{more}")),
        ],
        "app::ui",
    )
}

#[test]
fn contract_map_lays_views_out_as_a_sitemap() {
    use assay_graph::contract_map::{svg, text};
    use assay_graph::graph::Mark;
    let m = contracts(
        &[(
            "/t/ui.assay",
            "package app::ui
interface Api { fn go() -> u32 }
view Late { fn back() @opens(Menu) }
view Menu @entry {
    fn a() @opens(A)
    fn b() @opens(B)
}
view A { fn b() @opens(B) fn c() @opens(C) fn go() @calls(Api.go) }
view B { fn a() @opens(A) fn d() @opens(D) }
view C { }
view D { fn c() @opens(C) }
",
        )],
        "app::ui",
    );
    // The fewest steps, by the first way found; `A` and `B` open each other.
    assert_eq!(views(&m), ["Late -", "Menu 0", "A 1 < Menu.a", "B 1 < Menu.b", "C 2 < A.c", "D 2 < B.d"]);
    let node = |label: &str| m.nodes.iter().find(|n| n.label == label).unwrap();
    assert_eq!(["Menu", "A", "B", "C", "D", "Api"].map(|l| node(l).col), [0, 1, 1, 2, 2, 3]);
    // One nothing leads to is listed under the map, red as the checker says, and isn't one of
    // those with nothing to show.
    let late = node("Late");
    assert!(late.mark == Mark::Bad && !late.quiet);
    let drawn = svg(&m, true);
    assert!(drawn.contains(">Not reached</text>") && !drawn.contains("No links or promises") && !drawn.contains("NaN"));
    assert!(drawn.contains("data-id=\"view Late\""));
    // What a row does is written on it: a screen opened, or an operation called.
    let says: Vec<(Option<&str>, Option<&str>)> =
        node("A").rows.iter().map(|r| (r.opens.as_deref(), r.calls.as_deref())).collect();
    assert_eq!(says, [(Some("B"), None), (Some("C"), None), (None, Some("Api.go"))]);
    // As text, a tree.
    let t = text(&m);
    assert!(t.contains("\n  A   view\n    opened by: Menu.a\n"), "{t}");
    assert!(t.find("\n    C   view\n      opened by: A.c\n").unwrap() < t.find("\n  B   view\n").unwrap(), "{t}");
    assert!(t.contains("\nNot reached: Late\n\n  ✗ Late   view\n    back()\n      → opens Menu\n"), "{t}");

    // Screens are in the order of the actions that open them, not as declared, so which file
    // each is in doesn't matter.
    let menu =
        "package app::ui\nview Menu @entry { fn one() @opens(One) fn two() @opens(Two) fn three() @opens(Three) }\n";
    let rest = "package app::ui\nview Three { }\nview One { }\n";
    let m = contracts(
        &[("/t/a.assay", "package app::ui\nview Two { }\n"), ("/t/b.assay", menu), ("/t/c.assay", rest)],
        "app::ui",
    );
    assert_eq!(views(&m)[0], "Two 1 < Menu.two");
    let (t, drawn) = (text(&m), svg(&m, true));
    let sorted = |at: [Option<usize>; 3]| at.iter().all(|x| x.is_some()) && at.is_sorted();
    assert!(sorted(["One", "Two", "Three"].map(|n| t.find(&format!("\n  {n}   view")))), "{t}");
    assert!(sorted(["One", "Two", "Three"].map(|n| drawn.find(&format!("data-id=\"view {n}\"")))));

    // With no `@entry`, the ways in are the screens nothing opens, and then the first of those
    // that only open each other.
    let m = contracts(
        &[(
            "/t/ui.assay",
            "package app::ui
view X { fn y() @opens(Y) }
view Y { fn x() @opens(X) }
view Top { fn self() @opens(Top) fn sub() @opens(Sub) }
view Sub { }
",
        )],
        "app::ui",
    );
    assert_eq!(views(&m), ["X 0", "Y 1 < X.y", "Top 0", "Sub 1 < Top.sub"]);

    // A screen another package opens has a way in.
    let m = contracts(
        &[
            ("/t/a.assay", "package app::shell\nuse app::ui::*\nview Shell @entry { fn go() @opens(Inner) }\n"),
            ("/t/ui.assay", "package app::ui\nview Own @entry { }\nview Inner { }\n"),
        ],
        "app::ui",
    );
    assert_eq!(views(&m), ["Own 0", "Inner 0"]);
    assert_eq!(
        m.nodes.iter().map(|n| (n.label.as_str(), n.col)).collect::<Vec<_>>(),
        [("Own", 1), ("Inner", 1), ("app::shell", 0)],
        "callers stay on the left"
    );
}

#[test]
fn contract_map_hides_the_calls_of_many_views() {
    use assay_graph::contract_map::{svg, LinkKind};
    let calls = |n: usize| {
        let rows: String = (0..n).map(|i| format!("    fn f{i}() @calls(Api.go)\n")).collect();
        contracts(&[("/t/ui.assay", &format!("package app::ui\ninterface Api {{ fn go() -> u32 }}\nview Main @entry {{\n{rows}}}\nview Uses @entry {{ uses Api }}\n"))], "app::ui")
    };
    let m = calls(12);
    assert_eq!(m.links.iter().filter(|l| l.kind == LinkKind::Calls).count(), 13);
    assert!(m.links.iter().all(|l| l.quiet));
    // A label hides and shows with its line.
    let drawn = svg(&m, true);
    assert!(
        drawn.contains("g.fg-e.nav{display:none}")
            && drawn.contains("<g class=\"fg-e nav\"")
            && !drawn.contains("<g class=\"fg-e\"")
    );
    let m = calls(11);
    assert!(m.links.len() == 12 && m.links.iter().all(|l| !l.quiet));
    assert!(svg(&m, true).contains("<g class=\"fg-e\""));
}

#[test]
fn contract_map_gathers_the_contracts_views_call() {
    use assay_graph::contract_map::{svg, text, CKind};
    // Six have a frame each.
    let m = screens_over(6, "");
    assert_eq!(m.nodes.iter().filter(|n| n.kind == CKind::Contract).count(), 6);
    assert!(!m.nodes.iter().any(|n| n.kind == CKind::Package));

    // Seven are one box, right of the screens, with a row each.
    let m = screens_over(7, "view Plain { uses Api0 }\n");
    let api = m.nodes.iter().find(|n| n.kind == CKind::Package).unwrap();
    assert_eq!((api.label.as_str(), api.col, api.rows.len()), ("app::api", 1, 7));
    assert!(!m.nodes.iter().any(|n| n.kind == CKind::Contract));
    let r = &api.rows[0];
    assert!(api.rows.iter().all(|r| r.file == Some(api.file)) && r.span != api.rows[1].span);
    assert_eq!(
        (r.text.as_str(), r.detail.as_deref(), r.ops.as_slice()),
        ("Api0", Some("@requires(P0 || Q || R)"), ["go(n) returns u32".to_string()].as_slice())
    );
    assert_eq!(lines(&m)[0], "view Screen0/act Calls package app::api/Api0 (go)");
    assert_eq!(lines(&m)[7], "view Plain Calls package app::api/Api0 ()");
    // The permission is shortened in the drawing, and whole in the text.
    let (drawn, t) = (svg(&m, true), text(&m));
    assert!(drawn.contains(">P0 +2</text>") && drawn.contains("> · Api0</tspan>") && !drawn.contains("NaN"));
    assert!(t.contains("\napp::api   package\n  Api0 @requires(P0 || Q || R): go(n) returns u32\n"), "{t}");
    // A line says what's called the same way either way.
    assert!(t.contains("act()\n    → calls Api0.go\n") && t.contains("Plain   view\n  → calls Api0\n"), "{t}");

    // One a component uses, or a promise is about, keeps its frame.
    let m = screens_over(7, "component Sync { uses Api3 }\nrules { screens_not_here: never_uses(Sync, Api5) }\n");
    let frames: Vec<&str> = m.nodes.iter().filter(|n| n.kind == CKind::Contract).map(|n| n.label.as_str()).collect();
    assert_eq!(frames, ["Api3", "Api5"]);
    assert_eq!(m.nodes.iter().find(|n| n.kind == CKind::Package).unwrap().rows.len(), 5);

    // The same every time.
    let again = screens_over(7, "view Plain { uses Api0 }\n");
    assert_eq!((drawn, t), (svg(&again, true), text(&again)));
}

#[test]
fn a_variant_is_not_a_type() {
    // `OutOfStock` is declared nowhere `b` can see: the other package's variant of that name
    // doesn't make it a type.
    let src =
        |decl: &str| format!("package p::b\n{decl}interface I {{ fn reserve(n: u32) -> Result<(), OutOfStock> }}\n");
    let found = |decl: &str| {
        let mut an = Analysis::new();
        an.set_file(
            PathBuf::from("/t/a.assay"),
            "package p::a\nenum CheckoutError { OutOfStock(id), Declined }\n".into(),
        );
        let f = an.set_file(PathBuf::from("/t/b.assay"), src(decl));
        assay_check::diagnostics::diagnostics(&an, f)
            .into_iter()
            .map(|d| format!("{} {}", d.code, d.message))
            .collect::<Vec<_>>()
    };
    let without = found("");
    assert!(
        without.len() == 1
            && without[0]
                .starts_with("N001 type `OutOfStock` is not declared (`OutOfStock` is a variant of `CheckoutError`"),
        "{without:?}"
    );
    assert_eq!(found("type OutOfStock\n"), Vec::<String>::new());
}

#[test]
fn types_and_units_are_checked() {
    const SKETCH: &str = include_str!("../../../examples/sketch/categorise.assay");
    let codes = |src: &str| -> Vec<(String, String)> {
        let mut an = Analysis::new();
        let f = an.set_file(PathBuf::from("/t/s.assay"), src.into());
        assay_check::diagnostics::diagnostics(&an, f).into_iter().map(|d| (d.code.to_string(), d.message)).collect()
    };
    // The examples are clean, and their units work out: `exp(-m.rate * o.expiry)` is
    // dimensionless, the price's slope in `m.spot` too, `latency(…)` is a time.
    for src in [PRICING, SHOP, SKETCH] {
        let found = codes(src);
        assert!(!found.iter().any(|(c, _)| c.starts_with('T') || c.starts_with('U')), "{found:?}");
    }
    // Break one thing at a time: each must be found.
    let faults: &[(&str, &str, &str, &str, &str)] = &[
        (PRICING, "exp(-m.rate * o.expiry)", "exp(-m.rate * m.vol)", "U002", "1/year^(3/2)"),
        (
            PRICING,
            "max(m.spot - o.strike * df, 0) <= v",
            "max(m.spot - m.rate, 0) <= v",
            "U001",
            "`m.rate` is in 1/year",
        ),
        (PRICING, "== m.spot - o.strike * df", "== m.spot - o.strike * df * o.expiry", "U001", "CCY·year"),
        (PRICING, "m.spot) tol abs(1e-3)", "m.vol) tol abs(1e-3)", "U001", "dimensionless"),
        (PRICING, "<= m.spot given o.right = Call", "<= m.spot given o.right = 1", "T001", "`o.right` is Right"),
        (PRICING, "m.vol = 0\n", "m.vol = 0[year]\n", "U003", "is in year"),
        (PRICING, "Market(100, 0.05, 0.2)) == 10.4506", "Market(100, 0.05)) == 10.4506", "T002", "missing field `vol`"),
        (
            PRICING,
            "OptionSpec(Call, 100, 1), Market(100, 0.05, 0.2)) == 10",
            "OptionSpec(Call, 100, 1[CCY]), Market(100, 0.05, 0.2)) == 10",
            "U003",
            "field `expiry`",
        ),
        (PRICING, "p.price(o with { right: Call }", "p.price(o with { right: 3 }", "T001", "field `right` is Right"),
        (PRICING, "p.price(o with { right: Call }", "p.price(o with { rite: Call }", "N001", "no field `rite`"),
        (PRICING, "where o.expiry > 0.0 tol rel", "where o.expiry tol rel", "T001", "true or false"),
        (PRICING, "p.price(o, m) is Err(Expired)", "p.price(o) is Err(Expired)", "T001", "takes 2 arguments"),
        (PRICING, "p.price(o, m) is Err(Expired)", "p.price(o, m) is Err(Call)", "T001", "variant of `Right`"),
        (PRICING, "@unit(1/year)", "@unit(1/yeer)", "N001", "unit `yeer`"),
        (PRICING, "spot: increasing", "spot: o.right < Put && increasing", "T001", "an order"),
        (SHOP, "s.available >= 0", "s.available >= \"none\"", "T001", "is text"),
        (SHOP, "<= 300[ms]", "<= 300[req]", "U001", "in req"),
        (SHOP, "o.state in [Paid, Shipped]", "o.state in [Paid, 2]", "T001", "a list holds one type"),
        (SHOP, "s.available >= 0", "s.available + true >= 0", "T001", "needs numbers"),
        (SKETCH, "== sum(txns.amount)", "== count(txns)", "U001", "in GBP"),
        (SKETCH, "-23.10)) == Groceries", "-23.10, 1)) == Groceries", "T001", "has 3 fields"),
        (SKETCH, "== Groceries", "== 4", "T001", "is Category"),
    ];
    for (src, old, new, code, frag) in faults {
        assert_eq!(src.matches(old).count(), 1, "not unique: {old}");
        let found = codes(&src.replace(old, new));
        assert!(
            found.iter().any(|(c, m)| c == code && m.contains(frag)),
            "{new}: want {code} with `{frag}`, got {found:?}"
        );
    }
}

#[test]
fn hover_shows_units() {
    let md = hover_md(PRICING, "laws for m: Market { r: exp(m.ra$0te) > 0 }");
    assert!(md.contains("rate: f64 @unit(1/year)"), "{md}");
    let md = hover_md(PRICING, "laws for o: OptionSpec, m: Market { let fwd = m.spot * o.expiry\n x: fw$0d > 0 }");
    assert!(md.contains("@unit(CCY*year)"), "{md}");
}

/// Three screens over an order, one on the way in, and a status no screen shows.
const FLOW: &str = "package app
enum Status { Draft, Open, Done, Gone, Lost }
machine Status for db.Order.status {
    Draft -> Open
    Open -> Done | Gone
    Done -> Gone
    Gone -> Lost
}
enum Phase { Early, Late }
machine Phase { Early -> Late }
store db: postgres {
    frame Order { status: Status }
}
interface Api {
    fn create() -> Order
    fn place(o: Order) -> Order @to(Open)
    fn finish(o: Order) -> Order @to(Done)
    fn drop(o: Order) -> Order @to(Gone)
    fn edit(o: Order) -> Order @from(!Gone)
    fn note(o: Order) -> Order
}
view Orders @entry {
    fn create() @calls(Api.create)
    fn view_draft(order: Order) @opens(DraftPage) @when(order.status == Draft)
    fn view_order(order: Order) @opens(Details) @when(order.status != Draft)
}
view DraftPage @when(order.status == Draft) {
    param order: Order
    fn place() @calls(Api.place)
}
view Details @when(order.status in [Open, Done, Gone]) {
    param order: Order
    fn finish() @calls(Api.finish) @when(order.status == Open)
    fn edit() @calls(Api.edit)
    fn note() @calls(Api.note)
    fn give_back() @opens(Return)
}
view Return {
    param order: Order
    fn send() @calls(Api.note)
}
";

fn flow_of(src: &str) -> (Analysis, FileId, Vec<assay_graph::flow::Flow>) {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/flow.assay"), src.into());
    assert!(an.file(f).parse.errors.is_empty(), "{:?}", an.file(f).parse.errors);
    let fs = assay_graph::flow::flows(&an);
    (an, f, fs)
}

#[test]
fn flow_joins_screens_operations_and_the_machine() {
    use assay_graph::flow::{json, svg, text, Does, Role};
    let (_, _, fs) = flow_of(FLOW);
    // No screen is about `Phase`, so it has no flow.
    assert_eq!(fs.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["Order"]);
    let f = &fs[0];
    let screens: Vec<(&str, Role, Vec<&str>)> = f
        .screens
        .iter()
        .map(|s| (s.label.as_str(), s.role, s.states.iter().map(|x| x.name.as_str()).collect()))
        .collect();
    assert_eq!(
        screens,
        [
            ("Orders", Role::In, vec![]),
            ("DraftPage", Role::Home, vec!["Draft"]),
            ("Details", Role::Home, vec!["Open", "Done", "Gone"]),
            ("On no screen", Role::Nowhere, vec!["Lost"]),
            ("Return", Role::Side, vec![]),
        ]
    );
    let steps: Vec<String> = f
        .steps
        .iter()
        .map(|s| {
            format!(
                "{} > {}: {}",
                s.from,
                s.to,
                if s.by.is_empty() { format!("? {}", s.could.join(" ")) } else { s.by.join(" ") }
            )
        })
        .collect();
    assert_eq!(
        steps,
        [
            "state Draft > state Open: view DraftPage/place",
            "state Open > state Done: view Details/finish",
            "state Open > state Gone: ? Api.drop",
            "state Done > state Gone: ? Api.drop",
            "state Gone > state Lost: ? ",
        ]
    );
    let opens: Vec<&str> = f.opens.iter().map(|o| o.by.as_str()).collect();
    assert_eq!(opens, ["view Orders/view_draft", "view Orders/view_order", "view Details/give_back"]);
    // Creating one, and whatever a side screen calls, leave you nobody says where.
    assert_eq!(
        f.gaps(),
        [
            "Open → Gone: Api.drop could, but no screen offers it then",
            "Done → Gone: Api.drop could, but no screen offers it then",
            "Gone → Lost: no action on a screen does it",
            "Orders: where you are after create()",
            "Return: where you are after send()",
        ]
    );
    // `edit` is refused in Gone, as `assay check` says; a gap is no finding.
    assert_eq!(f.findings(), ["✗ Details.edit(): L007 offered in Gone, where it's refused"]);
    let does: Vec<(&str, Does)> = f.screens[2].rows.iter().map(|r| (r.name.as_str(), r.does)).collect();
    assert_eq!(
        does,
        [("finish", Does::Moves), ("edit", Does::Keeps), ("note", Does::Other), ("give_back", Does::Opens)]
    );

    // The drawing has every mark the panel follows, and is the same every time.
    let s = svg(f, true);
    assert!(!s.contains("NaN") && !s.contains("inf"), "{s}");
    for x in &f.screens {
        assert!(s.contains(&format!("data-id=\"{}\"", x.id)), "{}", x.id);
        assert!(x.states.iter().all(|y| s.contains(&format!("data-id=\"{}\"", y.id))));
    }
    assert!(s.contains("data-from=\"state Draft\" data-to=\"state Open\" data-from-row=\"view DraftPage/place\""));
    assert!(s.contains("data-from=\"view Details\" data-to=\"view Return\" data-from-row=\"view Details/give_back\""));
    let (_, _, again) = flow_of(FLOW);
    assert_eq!((s, text(f), json(&fs)), (svg(&again[0], true), text(&again[0]), json(&again)));
}

#[test]
fn flow_follows_the_cursor_and_draws_odd_machines() {
    use assay_graph::flow::{flows, pick, svg, text};
    // A second flow, whose statuses go round in a circle and one onto itself.
    let more = "enum Job { Idle, Busy }
machine Job for jobs.Task.state {
    Idle -> Busy
    Busy -> Busy | Idle
}
store jobs: celery {
    frame Task { state: Job }
}
interface Run {
    fn start(t: Task) -> Task @to(Busy)
    fn stop(t: Task) -> Task @to(Idle)
}
view TaskPage @entry {
    param task: Task
    fn start() @calls(Run.start)
    fn stop() @calls(Run.stop) @when(task.state == Busy)
}
";
    let src = format!("{FLOW}{more}");
    let (an, f, fs) = flow_of(&src);
    assert_eq!(fs.iter().map(|f| f.title.as_str()).collect::<Vec<_>>(), ["Order", "Task"]);
    let on = |s: &str| pick(&an, &fs, f, Some(src.find(s).unwrap() + 2));
    assert_eq!(on("Busy -> Busy"), Some(1));
    assert_eq!(on("Idle, Busy }"), Some(1));
    assert_eq!(on("stop() @calls"), Some(1));
    assert_eq!(on("send() @calls"), Some(0));
    assert_eq!(pick(&an, &fs, f, None), Some(0));
    assert_eq!(pick(&an, &[], f, None), None);
    for x in &fs {
        assert!(!svg(x, false).contains("NaN"));
        assert!(!text(x).is_empty());
    }
    // A screen nothing opens is red, so it's counted with the findings.
    let (_, _, lost) = flow_of(&FLOW.replace("    fn give_back() @opens(Return)\n", ""));
    assert!(lost[0].findings().contains(&"✗ Return: L011 nothing opens it".to_string()), "{:?}", lost[0].findings());
    // Specs without screens, or whose screens aren't about a machine, have none.
    let mut shop = Analysis::new();
    shop.set_file(PathBuf::from("/t/shop.assay"), SHOP.into());
    assert!(flows(&shop).is_empty());
}

#[test]
fn not_inside_names_its_scope() {
    let codes = |rules: &str| {
        strict_codes(&format!(
            "package app\nstore db: postgres {{ frame t {{ id: id @key }} }}\nrules {{\n{rules}\n}}\n"
        ))
    };
    // The scope by name, from §14 or a store's transaction: clean.
    assert_eq!(codes("    a: not_inside(await, scope: lock)\n    b: not_inside(net, scope: db.transaction)\n    c: not_inside(blocks, scope: executor)"), vec![]);
    // Unnamed, the effect and the scope could be read either way round.
    let ds = codes("    a: not_inside(await, lock)");
    assert_eq!(ds.len(), 1, "{ds:?}");
    assert_eq!(ds[0].0, "R002");
    assert!(ds[0].1.contains("`scope: lock`"), "{}", ds[0].1);
    // Another argument name, or no scope at all.
    assert!(codes("    a: not_inside(await, within: lock)")
        .iter()
        .any(|(c, m)| c == "R002" && m.contains("`within:`")));
    assert!(codes("    a: not_inside(await)").iter().any(|(c, _)| c == "R002"));
    // Words that are neither an effect nor a scope.
    let ds = codes("    a: not_inside(sleep, scope: mutex)");
    assert!(ds.iter().any(|(c, m)| c == "N001" && m.contains("`sleep` is not a known effect")), "{ds:?}");
    assert!(ds.iter().any(|(c, m)| c == "N001" && m.contains("`mutex` is not a scope")), "{ds:?}");
    // A transaction of something that isn't a store.
    assert!(codes("    a: not_inside(net, scope: cache.transaction)")
        .iter()
        .any(|(c, m)| c == "N001" && m.contains("`cache.transaction`")));
}

#[test]
fn delivery_names_its_operations() {
    let codes = |attrs: &str| {
        strict_codes(&format!(
            "package app\nexternal Hooks {{ fn receive(key: id, body: string) }}\n\
             external Sizes {{ fn receive(key: id, size: u32) }}\nexternal Typed {{ fn receive(key: id, body: u32) }}\n\
             interface Events {attrs} {{\n    async fn publish(key: id, body: string)\n    async fn next() -> (id, string)\n}}\n"
        ))
    };
    // Through the interface's own operations, or out to an external's: clean.
    assert_eq!(codes("@delivery(at_least_once, send: publish, receive: next) @ordering(per_key)"), vec![]);
    assert_eq!(codes("@delivery(at_most_once, send: publish, to: Hooks.receive)"), vec![]);
    let p001 = |attrs: &str, says: &str| {
        let ds = codes(attrs);
        assert!(ds.iter().any(|(c, m)| c == "P001" && m.contains(says)), "{attrs}: {ds:?}");
    };
    // Unnamed, or a receive and a destination both, or neither.
    p001("@delivery(at_least_once)", "names the operations a message goes through");
    p001("@delivery(at_least_once, send: publish, receive: next, to: Hooks.receive)", "names the operations");
    p001("@delivery(at_least_once, send: publish, via: next)", "no argument `via:`");
    // Operations it doesn't have, and a destination that isn't an external's.
    p001("@delivery(at_least_once, send: post, receive: next)", "`post` is not an operation of this interface");
    p001("@delivery(at_least_once, send: publish, to: Events.next)", "must name an operation of an external");
    p001("@delivery(at_least_once, send: publish, to: Hooks.send)", "must name an operation of an external");
    // Through an external, a message is the send's arguments its operation takes, by name.
    p001("@delivery(at_least_once, send: publish, to: Sizes.receive)", "takes `size`, which `publish` doesn't send");
    p001("@delivery(at_least_once, send: publish, to: Typed.receive)", "passes through unchanged");
    // Order of what? Nothing is carried.
    p001("@ordering(per_key)", "`@ordering` orders what `@delivery` carries");
}

#[test]
fn hover_first_entry_in_checked_block_is_clause_not_std() {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/shop.assay"), SHOP.into());
    // `idempotent:` is the first entry after `{` and shares its name with std `idempotent(call)`.
    let off = SHOP.find("idempotent:").unwrap() + 2;
    let h = hover(&an, f, off).expect("hover on first law entry");
    assert!(h.markdown.contains("*checked clause* `idempotent` in `laws`"), "{}", h.markdown);
    assert!(!h.markdown.contains("idempotent(call)"), "{}", h.markdown);

    // `stock:` is also the first entry after `{` in `invariants`.
    let off = SHOP.find("stock: for").unwrap() + 2;
    let h = hover(&an, f, off).expect("hover on first invariant entry");
    assert!(h.markdown.contains("*checked clause* `stock` in `invariants`"), "{}", h.markdown);
}

/// L004: a `given` value outside the field's `@range`, through type aliases.
#[test]
fn given_values_respect_ranges() {
    let head =
        "package t\n\ntype Years = f64 @range(0.0..=10.0)\nrecord O { expiry: Years, n: u32 @range(1..100), k: f64 }\n";
    let l004 = |entry: &str| -> Vec<String> {
        strict_codes(&format!("{head}laws for o: O {{\n    {entry}\n}}\n"))
            .into_iter()
            .filter(|(c, _)| c == "L004")
            .map(|(_, m)| m)
            .collect()
    };
    assert!(l004("a: o.k >= 0.0 given o.expiry = 0").is_empty());
    assert!(l004("a: o.k >= 0.0 given o.expiry = 10.0").is_empty());
    assert!(l004("a: o.k >= 0.0 given o.n = 99").is_empty());
    assert!(l004("a: o.k >= 0.0 given o.k = -5").is_empty());
    let m = l004("a: o.k >= 0.0 given o.expiry = 11");
    assert_eq!(m.len(), 1, "{m:?}");
    assert!(m[0].contains("`given o.expiry = 11` is outside the field's `@range(0.0..=10.0)`"), "{}", m[0]);
    assert_eq!(l004("a: o.k >= 0.0 given o.expiry = -1").len(), 1);
    // An exclusive upper bound excludes it.
    assert_eq!(l004("a: o.k >= 0.0 given o.n = 100").len(), 1);
    assert_eq!(l004("a: o.k >= 0.0 given o.n = 0").len(), 1);
}

/// Hover on a clause's name shows what it lowers to.
#[test]
fn clause_hover_shows_what_it_generates() {
    let text = include_str!("../../../examples/pricing/options.assay");
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/options.assay"), text.into());
    let at = text.find("    zero_vol:").unwrap() + 5;
    let md = hover(&an, f, at).unwrap().markdown;
    assert!(md.contains("**Generates**"), "{md}");
    assert!(md.contains("law zero_vol"), "{md}");
    assert!(md.contains("fix   m.vol = 0.0"), "{md}");
    assert!(md.contains("for   p: Pricer = Binomial | BlackScholes"), "{md}");
    // Only this clause.
    assert!(!md.contains("law bounds"), "{md}");
    // A file with an error isn't lowered.
    let bad = text.replacen("record Market", "record Market Oops", 1);
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/options.assay"), bad.clone());
    let at = bad.find("    zero_vol:").unwrap() + 5;
    assert!(hover(&an, f, at).unwrap().markdown.contains("Generates nothing while the file has errors"));
}

#[test]
fn allow_completes_and_explains_lints() {
    let entry = |x: &str| {
        format!("laws for p: Pricer, o: OptionSpec, m: Market {{\n    e: p.price(o, m) == p.price(o, m) {x}\n}}")
    };
    let got = labels(PRICING, &entry("@allow($0"));
    has(&got, &["float_compare", "unused_binder", "wide_integer"]);
    assert!(!got.iter().any(|l| l == "requires"), "{got:?}");
    has(&labels(PRICING, &entry("@allow(float_compare, $0")), &["because:"]);
    let md = hover_md(PRICING, &entry("@allow(float_com$0pare, because: \"x\")"));
    assert!(md.contains("assay::float_compare") && md.contains("lint L001"), "{md}");
}

#[test]
fn unimplemented_completes_its_levels() {
    let v = labels("", "component Late @unimplemented($0) {}");
    has(&v, &["info", "warning", "error"]);
}
