//! Linearizability end to end: a correct shared stock holds, and one with a check-then-act race
//! across two lock acquisitions is caught, shrunk and replayed (controlled threads).

#![cfg(feature = "shuttle")]

use assay_runtime::gen::{self, Gen};
use assay_runtime::lin::linearizable;
use assay_runtime::{check, Case, Config, Status, Stop};
use shuttle::sync::Mutex;
use std::cell::RefCell;
use std::sync::Arc;

trait Stock {
    fn reserve(&self, qty: u32) -> Result<(), ()>;
    fn release(&self, qty: u32);
}

#[derive(Clone, Debug)]
enum Call {
    Reserve(u32),
    Release(u32),
}

fn run<T: Stock + ?Sized>(s: &T, c: &Call) -> String {
    match c {
        Call::Reserve(q) => format!("{:?}", s.reserve(*q)),
        Call::Release(q) => format!("{:?}", s.release(*q)),
    }
}

/// The sequential model.
#[derive(Debug)]
struct Simple(RefCell<u32>);

impl Stock for Simple {
    fn reserve(&self, qty: u32) -> Result<(), ()> {
        let mut s = self.0.borrow_mut();
        if *s >= qty {
            *s -= qty;
            Ok(())
        } else {
            Err(())
        }
    }
    fn release(&self, qty: u32) {
        *self.0.borrow_mut() += qty;
    }
}

#[derive(Debug)]
struct Locked {
    stock: Mutex<u32>,
    /// Checks under one lock and takes under another: two reservations can both pass the check.
    racy: bool,
}

impl Stock for Locked {
    fn reserve(&self, qty: u32) -> Result<(), ()> {
        if self.racy {
            let enough = *self.stock.lock().unwrap() >= qty;
            if !enough {
                return Err(());
            }
            let mut s = self.stock.lock().unwrap();
            *s = s.saturating_sub(qty);
            return Ok(());
        }
        let mut s = self.stock.lock().unwrap();
        if *s >= qty {
            *s -= qty;
            Ok(())
        } else {
            Err(())
        }
    }
    fn release(&self, qty: u32) {
        *self.stock.lock().unwrap() += qty;
    }
}

fn gen_call(s: &mut assay_runtime::Source) -> Result<Call, assay_runtime::source::Overrun> {
    let q = gen::Int::new(1, 2).draw(s)? as u32;
    Ok(if s.choice(3)? == 0 { Call::Release(q) } else { Call::Reserve(q) })
}

fn body(racy: bool) -> impl FnMut(&mut Case) -> Result<(), Stop> {
    move |case| {
        let mut threads = Vec::new();
        for _ in 0..2 {
            let n = case.draw(&gen::Int::new(1, 2))?;
            let mut calls = Vec::new();
            for _ in 0..n {
                calls.push(gen_call(&mut case.source())?);
            }
            threads.push(calls);
        }
        case.note("threads", &threads);
        let subject = move || -> Arc<dyn Stock + Send + Sync> { Arc::new(Locked { stock: Mutex::new(2), racy }) };
        linearizable(
            case,
            &subject,
            Vec::new(),
            threads,
            run::<dyn Stock + Send + Sync>,
            &|| Box::new(Simple(RefCell::new(2))),
            run::<Simple>,
        )
    }
}

#[test]
fn a_locked_stock_is_linearizable() {
    let mut cfg = Config::gate("t", "locked", "rust");
    cfg.corpus = None;
    let v = check("locked", &cfg, body(false));
    assert_eq!(v.status, Status::Holds, "{v}");
    assert_eq!(v.threads, Some("controlled"));
}

#[test]
fn a_check_then_act_race_is_caught_and_replays() {
    let mut cfg = Config::gate("t", "racy", "rust");
    cfg.corpus = None;
    let v = check("racy", &cfg, body(true));
    assert_eq!(v.status, Status::Violated, "{v}");
    let cx = v.counterexample.as_ref().unwrap();
    assert!(cx.message.contains("no one-at-a-time order"), "{v}");
    // The shrunk choices replay the same failure.
    let mut again = cfg.clone();
    again.replay = assay_runtime::check::parse_choices(&cx.choices);
    let r = check("racy", &again, body(true));
    assert_eq!(r.status, Status::Violated, "{r}");
    assert_eq!(r.counterexample.unwrap().message, cx.message);
}
