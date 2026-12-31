//! Lowering the examples: snapshots of the text form, and the properties the runtime relies on.
//! Set `UPDATE_SNAPSHOTS=1` to rewrite the snapshots after an intended change, then review
//! the diff.

use assay_check::Analysis;
use assay_ir::*;
use std::path::PathBuf;

const EXAMPLES: &[(&str, &str)] = &[
    ("pricing", include_str!("../../../examples/pricing/options.assay")),
    ("shop", include_str!("../../../examples/shop/checkout.assay")),
    ("sketch", include_str!("../../../examples/sketch/categorise.assay")),
    ("concurrency", include_str!("../../../examples/concurrency/inventory.assay")),
];

fn module(src: &str) -> Module {
    let mut an = Analysis::new();
    let f = an.set_file(PathBuf::from("/t/spec.assay"), src.into());
    lower(&an, &[f])
}

fn check<'m>(m: &'m Module, name: &str) -> &'m Check {
    m.checks.iter().find(|c| c.name == name).unwrap_or_else(|| panic!("no check `{name}`"))
}

#[test]
fn snapshots() {
    let dir = PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").expect("run under cargo")).join("tests/snapshots");
    for (name, src) in EXAMPLES {
        let got = print::text(&module(src));
        let path = dir.join(format!("{name}.txt"));
        if std::env::var("UPDATE_SNAPSHOTS").is_ok() {
            std::fs::write(&path, &got).unwrap();
            continue;
        }
        let want = std::fs::read_to_string(&path).unwrap_or_default();
        assert!(got == want, "{name}: the IR changed; review it and rerun with UPDATE_SNAPSHOTS=1\n--- got\n{got}");
    }
}

#[test]
fn deterministic() {
    for (_, src) in EXAMPLES {
        assert_eq!(json(&module(src)), json(&module(src)));
    }
}

#[test]
fn every_example_lowers_completely() {
    for (name, src) in EXAMPLES {
        let m = module(src);
        let text = json(&m);
        assert!(!text.contains("\"unknown\""), "{name}: something wasn't lowered\n{}", print::text(&m));
    }
}

#[test]
fn laws_draw_inputs_fix_and_bound_them() {
    let m = module(EXAMPLES[0].1);
    let c = check(&m, "bounds");
    assert_eq!(c.kind, CheckKind::Law);
    // `except { MonteCarlo }` leaves the exact pricers.
    assert!(matches!(&c.binders[0], Binder::Impl { components, .. }
        if components.iter().map(|c| c.rsplit("::").next().unwrap()).collect::<Vec<_>>() == ["Binomial", "BlackScholes"]));
    // `given o.right = Call` fixes the input; `where o.expiry > 0.0` bounds the generator.
    assert!(
        matches!(&c.fixed[0], Fix::Value { path, value: Expr::Variant { name, .. } } if path == &["o", "right"] && name == "Call")
    );
    assert!(matches!(&c.refine[0], Refine { path, op: CmpOp::Gt, .. } if path == &["o", "expiry"]));
    assert!(c.assume.is_empty());
    // The chain `a <= v <= b` is two comparisons, both within the tolerance.
    let print = print::text(&m);
    assert!(print.contains("max(m.spot - o.strike * df, 0.0[CCY]) <=~ v && v <=~ m.spot"), "{print}");
}

#[test]
fn relational_forms_become_functions_of_the_input() {
    let m = module(EXAMPLES[0].1);
    let Expr::Rel { rel: Rel::Increasing, var, at, f } = &check(&m, "spot").body else { panic!() };
    assert_eq!(at.path().unwrap(), ["m", "spot"]);
    // `v` (a `let`) is inlined, and `m` becomes `m with { spot: x }`.
    assert_eq!(print::expr(f), format!("p.price(o, m with {{ spot: {var} }})?"));
    let Expr::Homogeneous { at, .. } = &check(&m, "scaling").body else { panic!() };
    assert_eq!(at.len(), 2);
    let print = print::text(&m);
    assert!(print.contains("slope(x ↦ BlackScholes.price(o, m with { spot: x })?, at m.spot)"), "{print}");
}

#[test]
fn literals_take_the_type_and_unit_they_meet() {
    let m = module(EXAMPLES[0].1);
    let print = print::text(&m);
    // `OptionSpec(Call, 100, 1)`: by position, every field named, ints read as floats in units.
    assert!(print.contains("OptionSpec { right: Right::Call, strike: 100.0[CCY], expiry: 1.0[year] }"), "{print}");
    assert!(print.contains("fix   m.vol = 0.0[1/year^(1/2)]"), "{print}");
    // Decimal stays exact; a `u32` stays an integer.
    let sketch = module(EXAMPLES[2].1);
    let j = json(&sketch);
    let one_line: String = j.split_whitespace().collect();
    assert!(one_line.contains(r#"{"op":"lit","value":{"kind":"decimal","value":"-23.10"},"unit":"GBP"}"#), "{j}");
    let s = print::text(&sketch);
    assert!(s.contains("amount: -23.10[GBP]"), "{s}");
}

#[test]
fn fallible_calls_say_whether_err_fails_the_case() {
    let m = module(EXAMPLES[0].1);
    // Left of `is`: the `Err` is the thing checked.
    let Expr::Is { value, .. } = &check(&m, "expired").body else { panic!() };
    assert!(matches!(&**value, Expr::Call { fallible: true, unwrap: false, .. }));
    // Under faults, actions may fail: `concurrently` and `then` don't unwrap.
    let shop = module(EXAMPLES[1].1);
    let c = check(&shop, "idempotent");
    assert!(matches!(&c.under, Some(Under { crash: true, faults }) if faults.len() == 2));
    let Expr::Then { action, .. } = &c.body else { panic!() };
    let Expr::Std { args, .. } = &**action else { panic!() };
    assert!(args.iter().all(|a| matches!(a, Expr::Call { unwrap: false, .. })));
}

#[test]
fn an_entry_under_replaces_its_groups() {
    // The shop's `declined`, run under a crash only: its own `under` replaces the group's.
    let src = EXAMPLES[1].1.replace(
        "    given Payments.charge = Err(Declined)\n",
        "    given Payments.charge = Err(Declined) under crash\n",
    );
    assert_ne!(src, EXAMPLES[1].1);
    let m = module(&src);
    assert!(matches!(&check(&m, "declined").under, Some(Under { crash: true, faults }) if faults.is_empty()));
    assert!(matches!(&check(&m, "idempotent").under, Some(Under { faults, .. }) if faults.len() == 2));
}

#[test]
fn formulas_run_over_their_operation_inputs() {
    let m = module(EXAMPLES[0].1);
    let c = check(&m, "matches_closed_form");
    assert_eq!(c.kind, CheckKind::Reference);
    assert_eq!(c.subject.as_ref().unwrap().op, "price");
    assert_eq!(c.binders.iter().map(|b| b.name()).collect::<Vec<_>>(), ["option", "market"]);
    assert_eq!(check(&m, "atm_call").kind, CheckKind::Example);
    assert_eq!(check(&m, "first_order").kind, CheckKind::Converges);
}

#[test]
fn definitions_carry_refinements() {
    let m = module(EXAMPLES[0].1);
    let market = m.types.iter().find(|t| t.name.ends_with("::Market")).unwrap();
    let TypeBody::Record { fields, .. } = &market.def else { panic!() };
    let vol = &fields[2].ty;
    assert_eq!(vol.unit.as_deref(), Some("1/year^(1/2)"));
    assert_eq!(vol.alias.as_deref().map(|a| a.rsplit("::").next().unwrap()), Some("Vol"));
    assert!(vol.range.as_ref().is_some_and(|r| r.inclusive));
    let bin = m.ifaces.iter().find(|i| i.name.ends_with("::Binomial")).unwrap();
    assert_eq!(bin.params[0].name, "steps");
    assert!(bin.ops.iter().all(|o| o.fallible));
}

#[test]
fn shadowed_let_in_relational_form_terminates_and_respects_binders() {
    let src = r#"package t::shadow

interface Fn { fn f(x: f64) -> f64 }
component C { provides Fn }

laws for p: Fn, x: f64 @range(0.0..=10.0) {
    let v = p.f(x)
    let v = v + 1.0
    mono: increasing(v, x)
}
"#;
    let m = module(src);
    let Expr::Rel { rel: Rel::Increasing, var, f, .. } = &check(&m, "mono").body else { panic!() };
    assert_eq!(print::expr(f), format!("p.f({var}) + 1.0"));

    // Inner binder shadowing in `mentions`.
    let e_forall = Expr::Forall {
        var: "x".into(),
        coll: Box::new(Expr::var("xs")),
        pred: Box::new(Expr::Cmp {
            cmp: CmpOp::Gt,
            a: Box::new(Expr::var("x")),
            b: Box::new(Expr::Lit { value: Lit::Int("0".into()), unit: None }),
            tolerant: false,
        }),
    };
    assert!(!e_forall.mentions("x"));
    assert!(e_forall.mentions("xs"));

    let e_implies = Expr::Implies {
        a: Box::new(Expr::Is {
            value: Box::new(Expr::var("r")),
            pattern: Pat::Variant {
                ty: "Result".into(),
                name: "Ok".into(),
                args: vec![Pat::Bind { name: "x".into() }],
            },
        }),
        b: Box::new(Expr::Cmp {
            cmp: CmpOp::Gt,
            a: Box::new(Expr::var("x")),
            b: Box::new(Expr::Lit { value: Lit::Int("0".into()), unit: None }),
            tolerant: false,
        }),
    };
    assert!(!e_implies.mentions("x"));
    assert!(e_implies.mentions("r"));
}

#[test]
fn cyclic_type_alias_does_not_overflow_stack() {
    let src = r#"package t::cycle

type A = B
type B = A

laws for x: A {
    trivial: x == x
}
"#;
    let m = module(src);
    let c = check(&m, "trivial");
    assert_eq!(c.binders.len(), 1);
    assert!(matches!(&c.binders[0], Binder::Gen { ty, .. } if matches!(ty.ty, Type::Unknown { .. })));
}

#[test]
fn cross_file_type_alias_lowers_attrs_in_origin_file() {
    let f1_src = r#"package t::defs

enum Tag { Good, Bad }
record Boxed { tag: Tag, n: i64 }
type GoodBox = Boxed @where(self.tag == Good)
"#;
    let f2_src = r#"package t::use_defs
use t::defs::GoodBox

laws for b: GoodBox {
    check_n: b.n == b.n
}
"#;
    let mut an = Analysis::new();
    let _f1 = an.set_file(PathBuf::from("/t/defs.assay"), f1_src.into());
    let f2 = an.set_file(PathBuf::from("/t/use.assay"), f2_src.into());
    let m = lower(&an, &[f2]);
    let c = check(&m, "check_n");
    let Binder::Gen { ty, .. } = &c.binders[0] else { panic!() };
    assert_eq!(ty.checks.len(), 1);
    // `Good` was resolved in `t::defs` (as a Variant of `t::defs::Tag`), NOT left Unknown!
    assert_eq!(print::expr(&ty.checks[0]), "self.tag == Tag::Good");
}

#[test]
fn entry_except_filters_impl_components() {
    let src = r#"package t::exc

interface Calc { fn id(x: i64) -> i64 }
component Fast { provides Calc }
component Slow { provides Calc }

laws for c: Calc, x: i64 {
    all_impls: c.id(x) == x
    only_fast: c.id(x) == x except { Slow }
}
"#;
    let m = module(src);
    let Binder::Impl { components: all, .. } = &check(&m, "all_impls").binders[0] else { panic!() };
    let Binder::Impl { components: fast, .. } = &check(&m, "only_fast").binders[0] else { panic!() };
    assert_eq!(all.len(), 2);
    assert_eq!(fast.iter().map(|c| short(c)).collect::<Vec<_>>(), vec!["Fast"]);
}

#[test]
fn pow_prints_right_associatively() {
    let a = || Box::new(Expr::var("a"));
    let b = || Box::new(Expr::var("b"));
    let c = || Box::new(Expr::var("c"));
    let left_nested =
        Expr::Arith { arith: ArithOp::Pow, a: Box::new(Expr::Arith { arith: ArithOp::Pow, a: a(), b: b() }), b: c() };
    let right_nested =
        Expr::Arith { arith: ArithOp::Pow, a: a(), b: Box::new(Expr::Arith { arith: ArithOp::Pow, a: b(), b: c() }) };
    assert_eq!(print::expr(&left_nested), "(a ^ b) ^ c");
    assert_eq!(print::expr(&right_nested), "a ^ b ^ c");
}

#[test]
fn wheres_keeps_eq_ne_and_non_ordered_in_assume() {
    let src = r#"package t::wheres

enum Color { Red, Blue }

laws for x: i64, y: i64, c: Color, s: string {
    mixed: x == x where x > 0 && x != 5 && y == 3 && c != Red && s > "a"
}
"#;
    let m = module(src);
    let c = check(&m, "mixed");
    // Only `x > 0` is an ordered numeric bound; `!=`, `==`, enum, and string stay in `assume`.
    assert_eq!(c.refine.len(), 1, "{:?}", c.refine);
    assert_eq!(c.refine[0].path, vec!["x"]);
    assert_eq!(c.refine[0].op, CmpOp::Gt);
    assert_eq!(c.assume.len(), 4, "{:?}", c.assume);
}

/// A formula's `reference` and `converges` entries generate the operation's inputs, so their
/// `where` can name them: constant bounds narrow the generator, the rest is assumed.
#[test]
fn a_formula_where_bounds_the_operations_inputs() {
    let src = r#"package t::formula

record In { x: f64, y: f64 }
interface Calc { fn run(input: In) -> f64 }
component Exact { provides Calc }
component Approx {
    provides Calc
    param steps: u32
}

formula Approx.run {
    close: reference(Exact.run, at: { steps: 100 }) where input.x >= 0.5 && input.x * input.y <= 1.0
}
"#;
    let c = check(&module(src), "close").clone();
    assert_eq!(c.binders.len(), 1);
    assert_eq!((c.refine.len(), c.assume.len()), (1, 1), "{:?} {:?}", c.refine, c.assume);
    assert_eq!(c.refine[0].path, vec!["input", "x"]);
    assert!(!format!("{:?}", c.assume).contains("Unknown"), "{:?}", c.assume);
}
