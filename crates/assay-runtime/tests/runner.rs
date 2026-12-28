//! The runner: determinism, edge cases first, shrinking, replay and vacuity.

use assay_runtime::gen::{list, Float, Gen, Id, Int, List, Variant};
use assay_runtime::{assume, check, ensure, Config, Status, Stop};

fn cfg(entry: &str) -> Config {
    Config::gate("tests::runner", entry, "rust")
}

#[test]
fn a_seed_gives_the_same_verdict() {
    let run = |seed_entry: &str| {
        let mut seen = Vec::new();
        let v = check("same", &cfg(seed_entry), |c| {
            seen.push(c.draw(&Float::new(-1e3, 1e3))?);
            Ok(())
        });
        assert_eq!(v.status, Status::Holds);
        seen
    };
    assert_eq!(run("a"), run("a"));
    assert_ne!(run("a"), run("b"), "another entry name gives another seed");
}

#[test]
fn edge_cases_run_first() {
    let g = Float::range(0.0, true, 100.0, false);
    let mut seen = Vec::new();
    let v = check("edges", &cfg("edges"), |c| {
        seen.push(c.draw(&g)?);
        Ok(())
    });
    assert_eq!(v.cases, 256);
    let first = &seen[..v.edge_cases as usize];
    for want in [f64::from_bits(1), 100.0, 100f64.next_down(), 1.0, 0.5] {
        assert!(first.contains(&want), "{want:e} not among the edge cases {first:?}");
    }
    assert!(seen.iter().all(|x| *x > 0.0 && *x <= 100.0));
}

#[test]
fn every_variant_and_both_list_ends_come_up_in_the_edge_phase() {
    let mut variants = Vec::new();
    let mut lens = Vec::new();
    let v = check("cover", &cfg("cover"), |c| {
        variants.push(c.draw(&Variant(4))?);
        lens.push(c.draw(&list(Int::new(0, 9), 0, 5))?.len());
        Ok(())
    });
    let e = v.edge_cases as usize;
    for k in 0..4 {
        assert!(variants[..e].contains(&k));
    }
    assert!(lens[..e].contains(&0) && lens[..e].contains(&1) && lens[..e].contains(&5));
}

#[test]
fn failures_shrink_to_the_boundary() {
    let v = check("small", &cfg("small"), |c| {
        let x = c.input("x", &Int::new(0, 1_000_000))?;
        ensure(x < 1000, || format!("{x} >= 1000"))
    });
    assert_eq!(v.status, Status::Violated);
    let ce = v.counterexample.unwrap();
    assert_eq!(ce.inputs, [("x".to_string(), "1000".to_string())], "{}", ce.message);
}

#[test]
fn lists_shrink_by_dropping_and_shrinking_elements() {
    let v = check("sum", &cfg("sum"), |c| {
        let xs = c.input("xs", &List { elem: Int::new(0, 100), min: 0, max: 20 })?;
        ensure(xs.iter().sum::<i128>() < 10, || "sum >= 10".into())
    });
    let ce = v.counterexample.expect("violated");
    assert_eq!(ce.inputs[0].1, "[10]");
}

#[test]
fn floats_shrink_near_the_boundary() {
    let v = check("float", &cfg("float"), |c| {
        let x = c.input("x", &Float::new(-1e9, 1e9))?;
        ensure(x < 1000.5, || format!("{x}"))
    });
    let ce = v.counterexample.expect("violated");
    let x: f64 = ce.inputs[0].1.parse().unwrap();
    assert!((1000.5..=1001.0).contains(&x), "shrunk to {x}");
}

#[test]
fn a_reported_counterexample_replays() {
    let body = |c: &mut assay_runtime::Case| -> Result<(), Stop> {
        let a = c.input("a", &Id::default())?;
        let b = c.input("b", &Id::default())?;
        ensure(a != b, || "same id twice".into())
    };
    let v = check("ids", &cfg("ids"), body);
    let ce = v.counterexample.expect("ids collide");
    assert_eq!(ce.inputs[0].1, ce.inputs[1].1);
    let mut replay = cfg("ids");
    replay.replay = assay_runtime::check::parse_choices(&ce.choices);
    let again = check("ids", &replay, body);
    assert_eq!(again.status, Status::Violated);
    assert_eq!(again.cases, 1);
    assert_eq!(again.counterexample.unwrap().inputs, ce.inputs);
}

#[test]
fn panics_are_failures() {
    let v = check("panics", &cfg("panics"), |c| {
        let x = c.draw(&Int::new(0, 100))?;
        if x > 50 {
            panic!("subject blew up at {x}");
        }
        Ok(())
    });
    let ce = v.counterexample.expect("violated");
    assert_eq!(ce.message, "panicked: subject blew up at 51");
}

#[test]
fn a_filter_that_rejects_most_cases_is_vacuous() {
    let v = check("picky", &cfg("picky"), |c| {
        let x = c.draw(&Int::new(0, 1000))?;
        assume(x == 7)?;
        Ok(())
    });
    assert_eq!(v.status, Status::Vacuous, "{v}");
    assert!(v.reason.unwrap().contains("rejected by `where`"));
}

#[test]
fn a_law_whose_actions_always_fail_is_vacuous() {
    // The idempotency law of the shop example, against a `place` that always fails: no
    // orders are written, so `count(...) <= 1` holds without ever testing anything.
    let v = check("idempotent", &cfg("idempotent"), |c| {
        let _key = c.draw(&Id::default())?;
        let place = || -> Result<u32, &str> { Err("PaymentUnavailable") };
        c.action(place());
        c.action(place());
        let orders = 0;
        ensure(orders <= 1, || "duplicate order".into())
    });
    assert_eq!(v.status, Status::Vacuous, "{v}");
    assert!(v.reason.unwrap().contains("returned Err"));

    // Faults make some actions fail; as long as some succeed, the law is exercised.
    let v = check("idempotent", &cfg("idempotent"), |c| {
        let fault = c.draw(&assay_runtime::gen::Bool)?;
        c.action(if fault { Err("Unavailable") } else { Ok(()) });
        Ok(())
    });
    assert_eq!(v.status, Status::Holds, "{v}");
    assert!(v.actions_err > 0 && v.actions_ok > 0);
}

#[test]
fn verdicts_serialise() {
    let v = check("json", &cfg("json"), |c| {
        let x = c.input("x", &Int::new(0, 10))?;
        ensure(x < 5, || "too big".into())
    });
    let j = v.json();
    assert!(j.contains("\"status\": \"violated\""), "{j}");
    assert!(j.contains(&format!("\"gen_version\": {}", assay_runtime::GEN_VERSION)));
    assert!(v.to_string().contains("replay with ASSAY_REPLAY="));
}

#[test]
fn generators_compose() {
    #[derive(Clone, Debug)]
    struct Line {
        qty: i128,
        sku: String,
    }
    let line = assay_runtime::gen::from_fn(|s| Ok(Line { sku: Id::default().draw(s)?, qty: Int::new(1, 99).draw(s)? }));
    let v = check("lines", &cfg("lines"), |c| {
        let lines = c.input("lines", &list(&line, 0, 8))?;
        ensure(lines.iter().all(|l| (1..=99).contains(&l.qty) && l.sku.starts_with("id")), || "bad line".into())
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

/// Lists repeat their values often enough to catch code that mishandles duplicates, even
/// when two random elements almost never collide (full-range integers), and shrinking
/// reaches the smallest list with a repeat.
#[test]
fn lists_repeat_values() {
    let g = list(Int::new(i64::MIN as i128, i64::MAX as i128), 0, 8);
    let has_repeat = |xs: &[i128]| xs.iter().enumerate().any(|(i, x)| xs[..i].contains(x));
    let (mut cases, mut repeats) = (0, 0);
    let v = check("repeats", &cfg("repeats"), |c| {
        let xs = c.draw(&g)?;
        cases += 1;
        repeats += has_repeat(&xs) as u32;
        Ok(())
    });
    assert_eq!(v.status, Status::Holds);
    assert!(repeats * 5 >= cases, "{repeats} of {cases} lists have a repeated value");
    // The longest edge case is one value repeated.
    let mut edges = Vec::new();
    check("edges", &cfg("repeat_edges"), |c| {
        if edges.len() < 3 {
            edges.push(c.draw(&g)?);
        }
        Ok(())
    });
    assert!(edges.iter().any(|xs| xs.len() == 8 && xs.iter().all(|x| *x == xs[0])), "{edges:?}");
    // "No duplicates" fails, and shrinks to two equal elements.
    let v = check("unique", &cfg("unique"), |c| {
        let xs = c.input("xs", &g)?;
        ensure(!has_repeat(&xs), || "a repeated value".into())
    });
    let ce = v.counterexample.expect("violated");
    assert_eq!(ce.inputs, vec![("xs".to_string(), "[0, 0]".to_string())], "{ce:?}");
}

#[test]
fn replay_runs_once_without_shrinking() {
    let mut calls = 0u32;
    let mut c = cfg("no_shrink");
    c.replay = Some(vec![500]);
    let v = check("no_shrink", &c, |case| {
        calls += 1;
        let x = case.input("x", &Int::new(0, 1_000_000))?;
        ensure(x < 10, || format!("x = {x}"))
    });
    assert_eq!(calls, 1, "replay must run the body exactly once without shrinking");
    assert_eq!(v.status, Status::Violated);
    let cx = v.counterexample.unwrap();
    assert_eq!(cx.shrinks, 0);
    assert_eq!(cx.inputs, vec![("x".to_string(), "500".to_string())]);
    assert_eq!(cx.choices, "500");

    // Soft failure during replay also reports Violated without shrinking.
    let mut soft_calls = 0u32;
    let v = check("soft_replay", &c, |case| {
        soft_calls += 1;
        let x = case.input("x", &Int::new(0, 1_000_000))?;
        case.soft_fail(5.0, assay_runtime::SoftLimit::Count(10), format!("soft at {x}"));
        Ok(())
    });
    assert_eq!(soft_calls, 1);
    assert_eq!(v.status, Status::Violated);
    let cx = v.counterexample.unwrap();
    assert_eq!(cx.shrinks, 0);
    assert_eq!(cx.message, "soft at 500");
}

#[test]
fn soft_failure_edge_cases() {
    // 1. SoftLimit::Fraction reports ran_body as the denominator, and NaN scores do not poison worst.
    let mut c = cfg("soft_frac");
    c.cases = 20;
    let mut idx = 0u32;
    let v = check("soft_frac", &c, |case| {
        let x = case.input("x", &Int::new(0, 100))?;
        idx += 1;
        // Reject a few cases so ran_body < v.cases (while keeping skipped * 2 <= cases).
        if idx <= 4 {
            return Err(Stop::Reject);
        }
        let score = if idx == 5 { f64::NAN } else { (x + 1) as f64 };
        case.soft_fail(score, assay_runtime::SoftLimit::Fraction(0.5), format!("miss at {x}"));
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let cx = v.counterexample.unwrap();
    let ran_body = v.cases - v.rejected;
    assert!(cx.message.contains(&format!("{} of {} cases missed", v.soft_failures, ran_body)), "{}", cx.message);

    // 2. Non-deterministic soft failure that fails to reproduce on worst replay still reports Violated.
    let mut c2 = cfg("soft_nondet");
    c2.cases = 10;
    let mut run_num = 0u32;
    let v = check("soft_nondet", &c2, |case| {
        let x = case.input("x", &Int::new(0, 100))?;
        run_num += 1;
        if run_num <= 10 {
            case.soft_fail(x as f64, assay_runtime::SoftLimit::Count(2), format!("transient {x}"));
        }
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let cx = v.counterexample.unwrap();
    assert!(cx.message.contains("did not reproduce on replay"), "{}", cx.message);
}
