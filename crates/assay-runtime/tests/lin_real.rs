//! Linearizability without the `shuttle` feature: the calls run on real threads, and the
//! verdict says so.

#![cfg(not(feature = "shuttle"))]

use assay_runtime::gen::{self, Gen};
use assay_runtime::lin::linearizable;
use assay_runtime::{check, Config, Status};
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

trait Counter {
    fn add(&self, n: u32) -> u32;
}

/// Gives the total after adding.
#[derive(Debug, Default)]
struct Simple(RefCell<u32>);

impl Counter for Simple {
    fn add(&self, n: u32) -> u32 {
        *self.0.borrow_mut() += n;
        *self.0.borrow()
    }
}

#[derive(Debug, Default)]
struct Locked(Mutex<u32>);

impl Counter for Locked {
    fn add(&self, n: u32) -> u32 {
        let mut v = self.0.lock().unwrap();
        *v += n;
        *v
    }
}

fn run<T: Counter + ?Sized>(c: &T, n: &u32) -> String {
    format!("{:?}", c.add(*n))
}

#[test]
fn real_threads_check_and_say_so() {
    let mut cfg = Config::gate("t", "counter", "rust");
    cfg.corpus = None;
    cfg.cases = 20;
    let v = check("counter", &cfg, |case| {
        let mut threads = Vec::new();
        for _ in 0..3 {
            let mut calls = Vec::new();
            for _ in 0..2 {
                calls.push(gen::Int::new(1, 3).draw(&mut case.source())? as u32);
            }
            threads.push(calls);
        }
        let subject = || -> Arc<dyn Counter + Send + Sync> { Arc::new(Locked::default()) };
        linearizable(
            case,
            &subject,
            Vec::new(),
            threads,
            run::<dyn Counter + Send + Sync>,
            &|| Box::new(Simple::default()),
            run::<Simple>,
        )
    });
    assert_eq!(v.status, Status::Holds, "{v}");
    assert_eq!(v.threads, Some("real"));
}
