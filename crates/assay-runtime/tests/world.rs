//! Stateful laws by hand, the way the emitter writes them: a small checkout over the world's
//! store and a fake payment provider, the shop example's laws and invariants, and planted
//! faults that each must be caught.

use assay_runtime::gen::{self, Gen};
use assay_runtime::source::{Overrun, Source};
use assay_runtime::{check, ensure, Case, Config, Db, Row, Status, Stop, Tx, Verdict, World};
use std::cell::Cell;

// ---------------------------------------------------------------- the code under test

#[derive(Clone, Debug, PartialEq)]
enum State {
    Pending,
    Paid,
}

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct OrdersRow {
    id: String,
    state: State,
    total: i64,
    idem_key: String,
}

impl Row for OrdersRow {
    const TABLE: &'static str = "orders";
    fn key(&self) -> String {
        self.id.clone()
    }
    fn unique(&self) -> Vec<(&'static str, String)> {
        vec![("idem_key", format!("{:?}", self.idem_key))]
    }
    fn column(&self, name: &str) -> Option<String> {
        match name {
            "state" if FAULT.with(|f| f.get()) != Fault::NoStateColumn => Some(format!("{:?}", self.state)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct StockRow {
    sku: String,
    available: i64,
}

impl Row for StockRow {
    const TABLE: &'static str = "stock";
    fn key(&self) -> String {
        self.sku.clone()
    }
    fn column(&self, _: &str) -> Option<String> {
        None
    }
}

#[derive(Clone, Debug, PartialEq)]
enum PayError {
    Declined,
    Unavailable,
}

#[derive(Clone, Debug, PartialEq)]
enum CheckoutError {
    OutOfStock,
    PaymentDeclined,
    PaymentUnavailable,
}

trait Payments {
    async fn charge(&self, amount: i64, idem_key: &str) -> Result<String, PayError>;
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    /// Charges again when an earlier order for the key is still Pending (its charge timed out).
    ChargePending,
    /// Keeps the reservation when the payment is declined.
    KeepOnDecline,
    /// Writes the new stock without checking that it suffices.
    Oversell,
    /// Marks the order Paid even when the charge failed.
    PaidOnError,
    /// Creates the order already Paid, skipping the machine's start.
    StartPaid,
    /// The row's `Row::column` has no arm for the machine's column.
    NoStateColumn,
}

struct Shop<P> {
    payments: P,
    db: Db,
    fault: Fault,
}

impl<P: Payments> Shop<P> {
    async fn place(&self, sku: &str, qty: i64, key: &str) -> Result<String, CheckoutError> {
        let id = format!("o-{key}");
        // Reserve: an order in Pending and the stock taken, or the earlier order for this key.
        loop {
            let mut tx = self.db.begin();
            if let Some(o) = tx.all::<OrdersRow>().await.into_iter().find(|o| o.idem_key == key) {
                if !(self.fault == Fault::ChargePending && o.state == State::Pending) {
                    return Ok(o.id);
                }
                break;
            }
            let Some(mut s) = tx.get::<StockRow>(sku).await else { return Err(CheckoutError::OutOfStock) };
            if s.available < qty && self.fault != Fault::Oversell {
                return Err(CheckoutError::OutOfStock);
            }
            s.available -= qty;
            tx.update(s);
            let state = if self.fault == Fault::StartPaid { State::Paid } else { State::Pending };
            tx.insert(OrdersRow { id: id.clone(), state, total: qty * 10, idem_key: key.into() });
            match tx.commit().await {
                Ok(()) => break,
                Err(assay_runtime::StoreError::Conflict { .. }) => continue,
                // Another place with this key got there first.
                Err(_) => return Ok(id),
            }
        }
        let paid = self.payments.charge(qty * 10, key).await;
        let mut tx = self.db.begin();
        match paid {
            Ok(_) => {
                let mut o = tx.get::<OrdersRow>(&id).await.expect("reserved");
                o.state = State::Paid;
                tx.update(o);
                tx.commit().await.map_err(|_| CheckoutError::PaymentUnavailable)?;
                Ok(id)
            }
            Err(e) if self.fault == Fault::PaidOnError => {
                let mut o = tx.get::<OrdersRow>(&id).await.expect("reserved");
                o.state = State::Paid;
                tx.update(o);
                let _ = tx.commit().await;
                Err(if e == PayError::Declined {
                    CheckoutError::PaymentDeclined
                } else {
                    CheckoutError::PaymentUnavailable
                })
            }
            Err(e) => {
                if self.fault != Fault::KeepOnDecline {
                    release(&mut tx, &id, sku, qty).await;
                    let _ = tx.commit().await;
                }
                Err(if e == PayError::Declined {
                    CheckoutError::PaymentDeclined
                } else {
                    CheckoutError::PaymentUnavailable
                })
            }
        }
    }
}

async fn release(tx: &mut Tx, id: &str, sku: &str, qty: i64) {
    tx.delete::<OrdersRow>(id);
    if let Some(mut s) = tx.get::<StockRow>(sku).await {
        s.available += qty;
        tx.update(s);
    }
}

// ---------------------------------------------------------------- what the emitter writes

#[derive(Clone, Debug)]
#[allow(dead_code)]
struct PaymentsCharge {
    amount: i64,
    idem_key: String,
    ok: bool,
}

struct FakePayments(World);

impl Payments for FakePayments {
    async fn charge(&self, amount: i64, idem_key: &str) -> Result<String, PayError> {
        self.0
            .call(
                "Payments.charge",
                |r: &Result<String, PayError>| PaymentsCharge { amount, idem_key: idem_key.to_string(), ok: r.is_ok() },
                |s: &mut Source| -> Result<_, Overrun> { Ok(Ok(gen::Id::default().draw(s)?)) },
                |s: &mut Source| -> Result<_, Overrun> {
                    Ok(Err(if gen::Bool.draw(s)? { PayError::Unavailable } else { PayError::Declined }))
                },
            )
            .await
    }
}

thread_local! {
    static FAULT: Cell<Fault> = const { Cell::new(Fault::None) };
}

/// The store's starting rows (bounded by `stock`'s `available >= 0`), the machine and the
/// invariants.
fn setup(c: &mut Case, w: &World, need: Option<(&str, i64)>) -> Result<(), Stop> {
    // The `where` reads the store: the starting stock is drawn again until it holds.
    let stock = gen::keyed(|s: &mut Source, sku: String| {
        Ok(StockRow { sku, available: gen::Int::new(0, i64::MAX as i128).draw(s)? as i64 })
    });
    let mut held = false;
    for _ in 0..16 {
        w.clear();
        w.seed(c.draw(&stock)?);
        if need.is_none_or(|(sku, qty)| w.rows::<StockRow>().iter().any(|s| s.sku == sku && s.available >= qty)) {
            held = true;
            break;
        }
    }
    assay_runtime::assume(held)?;
    c.note("db.stock", &w.rows::<StockRow>());
    w.machine("State", "orders", "state", &[("Pending", "Paid")], &["Pending"]);
    w.invariant("stock", false, |w| {
        let rows = w.rows::<StockRow>();
        ensure(rows.iter().all(|s| s.available >= 0), || format!("{rows:?}"))
    });
    w.invariant("charged", false, |w| {
        let calls = w.calls::<PaymentsCharge>("Payments.charge");
        for o in w.rows::<OrdersRow>().iter().filter(|o| o.state == State::Paid) {
            let n = calls.iter().filter(|c| c.idem_key == o.idem_key && c.ok).count();
            ensure(n == 1, || format!("order {} was charged {n} times", o.id))?;
        }
        Ok(())
    });
    Ok(())
}

fn shop(w: &World) -> Shop<FakePayments> {
    Shop { payments: FakePayments(w.clone()), db: w.db(), fault: FAULT.with(|f| f.get()) }
}

/// `idempotent: concurrently(s.place(…), s.place(…)) then count(db.orders where .idem_key == key) <= 1`
/// under faults(Payments), crash.
fn idempotent() -> Verdict {
    idempotent_with(Config::gate("t", "idempotent", "rust"))
}

fn idempotent_with(cfg: Config) -> Verdict {
    check("idempotent", &cfg, |c: &mut Case| -> Result<(), Stop> {
        let w = c.world();
        let sku = c.input("sku", &gen::Id::default())?;
        let qty = c.input("qty", &gen::Int::new(1, 5))? as i64;
        let key = c.input("key", &gen::Id::default())?;
        setup(c, &w, None)?;
        w.faults("Payments");
        w.crash()?;
        let s = shop(&w);
        let rs = w.run(async {
            w.concurrently(vec![Box::pin(s.place(&sku, qty, &key)), Box::pin(s.place(&sku, qty, &key))]).await
        })?;
        for r in rs.into_iter().flatten() {
            c.action(r.unwrap_or(Err(CheckoutError::PaymentUnavailable)));
        }
        let n = w.rows::<OrdersRow>().iter().filter(|o| o.idem_key == key).count();
        ensure(n <= 1, || format!("{n} orders for one key"))?;
        w.settle()
    })
}

/// `declined: s.place(…) is Err(PaymentDeclined) && unchanged(db.orders, db.stock)`
/// given Payments.charge = Err(Declined), where the stock suffices.
fn declined() -> Verdict {
    let cfg = Config::gate("t", "declined", "rust");
    check("declined", &cfg, |c: &mut Case| -> Result<(), Stop> {
        let w = c.world();
        let sku = c.input("sku", &gen::Id::default())?;
        let qty = c.input("qty", &gen::Int::new(1, 5))? as i64;
        let key = c.input("key", &gen::Id::default())?;
        setup(c, &w, Some((&sku, qty)))?;
        w.fix("Payments.charge", || -> Result<String, PayError> { Err(PayError::Declined) });
        let before = w.snapshot();
        let s = shop(&w);
        let Some(r) = w.run(s.place(&sku, qty, &key))? else { return Err(Stop::Inconclusive) };
        ensure(r == Err(CheckoutError::PaymentDeclined), || format!("got {r:?}"))?;
        ensure(w.unchanged(&before, &["orders", "stock"]), || "orders or stock changed".into())?;
        w.settle()
    })
}

fn with_fault<T>(f: Fault, run: impl FnOnce() -> T) -> T {
    FAULT.with(|x| x.set(f));
    let r = run();
    FAULT.with(|x| x.set(Fault::None));
    r
}

#[test]
fn the_correct_shop_holds() {
    for v in [idempotent(), declined()] {
        assert_eq!(v.status, Status::Holds, "{v}");
    }
}

#[test]
fn each_planted_fault_is_caught() {
    for (fault, by) in [
        (Fault::ChargePending, "idempotent"),
        (Fault::KeepOnDecline, "declined"),
        (Fault::Oversell, "idempotent"),
        (Fault::PaidOnError, "idempotent"),
        (Fault::StartPaid, "idempotent"),
        (Fault::NoStateColumn, "idempotent"),
    ] {
        let v = with_fault(fault, || if by == "idempotent" { idempotent() } else { declined() });
        assert_eq!(v.status, Status::Violated, "{fault:?} survived:\n{v}");
        println!("{fault:?}:\n{v}\n");
    }
}

#[test]
fn a_failure_replays_from_its_choices() {
    let v = with_fault(Fault::ChargePending, idempotent);
    let cx = v.counterexample.expect("violated");
    let mut cfg = Config::gate("t", "idempotent", "rust");
    cfg.replay = assay_runtime::check::parse_choices(&cx.choices);
    let again = with_fault(Fault::ChargePending, || idempotent_with(cfg));
    assert_eq!(again.status, Status::Violated);
    assert_eq!(again.counterexample.expect("violated").message, cx.message);
}

#[test]
fn tx_update_on_new_row_checks_machine_start_state() {
    let mut cfg = Config::gate("t", "update_start", "rust");
    cfg.cases = 1;
    let v = check("update_start", &cfg, |c| {
        let w = c.world();
        w.machine("State", "orders", "state", &[("Pending", "Paid")], &["Pending"]);
        let db = w.db();
        let _ = w.run(async {
            let mut tx = db.begin();
            tx.update(OrdersRow { id: "o1".into(), state: State::Paid, total: 10, idem_key: "k1".into() });
            tx.commit().await
        })?;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let msg = &v.counterexample.unwrap().message;
    assert!(msg.contains("starts in Paid"), "{msg}");
}

#[test]
fn tx_delete_then_insert_same_key_replaces_row() {
    let mut cfg = Config::gate("t", "delete_insert", "rust");
    cfg.cases = 1;
    let v = check("delete_insert", &cfg, |c| {
        let w = c.world();
        w.machine("State", "orders", "state", &[("Pending", "Paid")], &["Pending"]);
        w.seed(vec![OrdersRow { id: "o1".into(), state: State::Paid, total: 10, idem_key: "k1".into() }]);
        let db = w.db();
        let r = w.run(async {
            let mut tx = db.begin();
            tx.delete::<OrdersRow>("o1");
            tx.insert(OrdersRow { id: "o1".into(), state: State::Pending, total: 20, idem_key: "k2".into() });
            tx.commit().await
        })?;
        ensure(r == Some(Ok(())), || format!("commit failed: {r:?}"))?;
        let rows = w.rows::<OrdersRow>();
        ensure(rows.len() == 1 && rows[0].total == 20 && rows[0].state == State::Pending, || format!("{rows:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn machine_violation_does_not_trigger_crash_step() {
    let mut cfg = Config::gate("t", "no_crash_after_machine", "rust");
    // Choice 1 sets crash_at = 1 (first effectful operation).
    cfg.replay = Some(vec![1]);
    let v = check("no_crash_after_machine", &cfg, |c| {
        let w = c.world();
        w.machine("State", "orders", "state", &[("Pending", "Paid")], &["Pending"]);
        w.crash()?;
        let db = w.db();
        let _ = w.run(async {
            let mut tx = db.begin();
            tx.insert(OrdersRow { id: "o1".into(), state: State::Paid, total: 10, idem_key: "k1".into() });
            tx.commit().await
        })?;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let cx = v.counterexample.unwrap();
    assert!(cx.message.contains("starts in Paid"), "{}", cx.message);
    let steps = cx.inputs.iter().find(|(k, _)| k == "steps").map(|(_, v)| v.as_str()).unwrap_or("");
    assert!(!steps.contains("crash"), "unexpected crash step after machine violation: {steps}");
}

// ---------------------------------------------------------------- synchronous externals

/// A synchronous call of a fake `Clock.stamp`: `Ok(7)`, or `Err("down")` under a fault.
fn stamp(w: &World) -> Result<i64, &'static str> {
    w.call_sync(
        "Clock.stamp",
        |r: &Result<i64, &'static str>| StampCall { ok: r.is_ok() },
        |_: &mut Source| -> Result<Result<i64, &'static str>, Overrun> { Ok(Ok(7)) },
        |_: &mut Source| -> Result<Result<i64, &'static str>, Overrun> { Ok(Err("down")) },
    )
}

#[derive(Clone, Debug)]
struct StampCall {
    ok: bool,
}

/// Runs `body` as one case that replays `choices`.
fn one(choices: &[u64], body: impl Fn(&mut Case) -> Result<(), Stop>) -> Verdict {
    let mut cfg = Config::gate("t", "sync", "rust");
    cfg.cases = 1;
    cfg.replay = Some(choices.to_vec());
    check("sync", &cfg, body)
}

#[test]
fn a_synchronous_call_returns_the_given_response() {
    let v = one(&[], |c| {
        let w = c.world();
        w.faults("Clock");
        w.fix("Clock.stamp", || -> Result<i64, &'static str> { Ok(42) });
        let r = w.run(async { stamp(&w) })?;
        ensure(r == Some(Ok(42)), || format!("got {r:?}"))?;
        ensure(w.calls::<StampCall>("Clock.stamp").len() == 1, || "the call wasn't recorded".into())
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn a_generated_response_is_ok_without_faults() {
    let v = one(&[], |c| {
        let w = c.world();
        let r = w.run(async { stamp(&w) })?;
        ensure(r == Some(Ok(7)), || format!("got {r:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn under_faults_a_synchronous_call_returns_a_declared_err() {
    let v = one(&[1], |c| {
        let w = c.world();
        w.faults("Clock");
        let r = w.run(async { stamp(&w) })?;
        ensure(r == Some(Err("down")), || format!("got {r:?}"))?;
        let calls = w.calls::<StampCall>("Clock.stamp");
        ensure(calls.len() == 1 && !calls[0].ok, || format!("{calls:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn under_faults_a_synchronous_call_can_time_out_and_cut_the_action_short() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let after = Cell::new(false);
        let r = w.run(async {
            let s = stamp(&w);
            after.set(true);
            s
        })?;
        ensure(r.is_none(), || format!("the action wasn't cut short: {r:?}"))?;
        ensure(!after.get(), || "the caller heard back from a timed-out call".into())?;
        // The call took effect: it is recorded.
        ensure(w.calls::<StampCall>("Clock.stamp").len() == 1, || "the timed-out call wasn't recorded".into())?;
        // The world goes on: the next action runs.
        let again = w.run(async { 5 })?;
        ensure(again == Some(5), || format!("{again:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn a_timed_out_synchronous_call_inside_concurrently_drops_only_its_action() {
    let v = one(&[0, 2], |c| {
        let w = c.world();
        w.faults("Clock");
        let rs = w.run(async {
            w.concurrently(vec![
                Box::pin(async {
                    stamp(&w).ok();
                    1
                }),
                Box::pin(async { 2 }),
            ])
            .await
        })?;
        ensure(rs.is_some(), || "the run was cut short".into())?;
        let rs = rs.unwrap();
        ensure(rs[0].is_none() && rs[1] == Some(2), || format!("{rs:?}"))?;
        ensure(w.calls::<StampCall>("Clock.stamp").len() == 1, || "the call wasn't recorded".into())
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn under_crash_a_restart_follows_a_synchronous_call() {
    let v = one(&[1], |c| {
        let w = c.world();
        w.crash()?; // the crash is after the first effect
        let after = Cell::new(false);
        let r = w.run(async {
            let s = stamp(&w);
            after.set(true);
            s
        })?;
        ensure(r.is_none() && !after.get(), || format!("the crash didn't stop the action: {r:?}"))?;
        ensure(w.calls::<StampCall>("Clock.stamp").len() == 1, || "the call wasn't recorded".into())?;
        // Restarted: the process runs again, and the crash doesn't repeat.
        let again = w.run(async { stamp(&w) })?;
        ensure(again == Some(Ok(7)), || format!("after the restart: {again:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn a_panic_that_is_not_the_marker_propagates() {
    let v = one(&[], |c| {
        let w = c.world();
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = w.run(async {
                let _ = stamp(&w);
                std::panic::resume_unwind(Box::new("real bug"));
                #[allow(unreachable_code)]
                ()
            });
        }));
        let p = r.expect_err("the panic was swallowed");
        ensure(p.downcast_ref::<&str>() == Some(&"real bug"), || "the payload changed".into())
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn a_subject_that_catches_the_unwind_fails_the_case() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let r = w.run(async {
            // The subject's own `catch_unwind` swallows assay's marker, and goes on.
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stamp(&w)));
            5
        })?;
        let _ = r;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let m = v.counterexample.unwrap().message;
    assert!(m.contains("subject caught assay's timeout unwind"), "{m}");
}

#[test]
fn the_same_choices_replay_the_same_synchronous_outcome() {
    let run = || {
        let out = std::cell::RefCell::new(Vec::new());
        let v = one(&[1], |c| {
            let w = c.world();
            w.faults("Clock");
            let r = w.run(async { stamp(&w) })?;
            out.borrow_mut().push(format!("{r:?} {:?}", w.calls::<StampCall>("Clock.stamp")));
            Ok(())
        });
        assert_eq!(v.status, Status::Holds, "{v}");
        out.into_inner()
    };
    let (a, b) = (run(), run());
    assert!(!a.is_empty());
    assert_eq!(a, b);
}

#[test]
fn a_lock_poisoned_by_a_cut_short_call_makes_the_case_inconclusive_not_violated() {
    // The invariant-walk shape: one component, a call that times out while it holds its lock,
    // then another operation on the same component that locks.
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let w2 = w.clone();
        let lock = std::sync::Arc::new(std::sync::Mutex::new(0));
        let held = lock.clone();
        let r = w.run(async move {
            let _held = held.lock().unwrap();
            stamp(&w2)
        })?;
        ensure(r.is_none(), || format!("{r:?}"))?;
        let again = lock.clone();
        w.run(async move {
            *again.lock().unwrap() += 1;
        })?;
        Ok(())
    });
    assert_ne!(v.status, Status::Violated, "{v}");
    assert_eq!(v.status, Status::Vacuous, "{v}");
    let r = v.reason.clone().unwrap_or_default();
    assert!(r.contains("poisoned by assay's cut-short"), "{r}");
}

#[test]
fn a_real_poison_error_without_a_cut_short_still_fails_the_case() {
    let v = one(&[], |c| {
        let w = c.world();
        let lock = std::sync::Arc::new(std::sync::Mutex::new(0));
        let l = lock.clone();
        let _ = std::thread::spawn(move || {
            let _g = l.lock().unwrap();
            panic!("a real bug");
        })
        .join();
        w.run(async { *lock.lock().unwrap() += 1 })?;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
}

#[test]
fn a_subject_that_catches_the_unwind_and_then_awaits_fails_the_case() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let _ = w.run(async {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stamp(&w)));
            yield_later().await;
            5
        })?;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let m = v.counterexample.unwrap().message;
    assert!(m.contains("subject caught assay's timeout unwind"), "{m}");
}

async fn yield_later() {
    assay_runtime::world::yield_now().await
}

#[test]
fn a_subject_that_catches_the_unwind_and_calls_again_fails_the_case() {
    // The first call times out and is caught; the second is a call too, and times out uncaught.
    let v = one(&[2, 2], |c| {
        let w = c.world();
        w.faults("Clock");
        let _ = w.run(async {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stamp(&w)));
            stamp(&w)
        })?;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let m = v.counterexample.unwrap().message;
    assert!(m.contains("subject caught assay's timeout unwind"), "{m}");
}

#[test]
fn a_synchronous_call_outside_run_that_times_out_is_inconclusive_not_a_panic() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let _ = stamp(&w); // a `then` check's call: outside `w.run`
        Ok(())
    });
    assert_ne!(v.status, Status::Violated, "{v}");
    assert_eq!(v.status, Status::Vacuous, "{v}");
}

#[test]
fn a_timeout_that_is_also_the_crash_point_leaves_nothing_hung_after_the_restart() {
    // Choices: the crash point (after the first effect), then the call's outcome: a timeout.
    let v = one(&[1, 2], |c| {
        let w = c.world();
        w.faults("Clock");
        w.crash()?;
        let r = w.run(async { stamp(&w) })?;
        ensure(r.is_none(), || format!("{r:?}"))?;
        let again = w.run(async {
            assay_runtime::world::yield_now().await;
            3
        })?;
        ensure(again == Some(3), || format!("a later action was reported cut short: {again:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

struct PanicOnDrop;

impl Drop for PanicOnDrop {
    fn drop(&mut self) {
        panic!("destructor bug");
    }
}

#[test]
fn a_panicking_destructor_during_the_unwind_is_explained() {
    if std::env::var_os("ASSAY_TEST_DROP_PANIC").is_some() {
        let _ = one(&[2], |c| {
            let w = c.world();
            w.faults("Clock");
            let _ = w.run(async {
                let _g = PanicOnDrop;
                stamp(&w)
            })?;
            Ok(())
        });
        return;
    }
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_panicking_destructor_during_the_unwind_is_explained", "--nocapture", "--test-threads=1"])
        .env("ASSAY_TEST_DROP_PANIC", "1")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success(), "expected an abort: {err}");
    assert!(err.contains("a panic while assay's cut-short marker is outstanding"), "{err}");
}

// ---------------------------------------------------------------- second fix round (N1-N6)

/// Runs a test again in a subprocess (it may abort), with `env` set, and gives its stderr and success.
fn rerun(test: &str, env: &str) -> (bool, String) {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(env, "1")
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stderr).into_owned())
}

/// An RAII guard whose destructor calls a synchronous external.
struct Lease<'a>(&'a World);

impl Drop for Lease<'_> {
    fn drop(&mut self) {
        let _ = stamp(self.0);
    }
}

#[test]
fn a_destructor_that_calls_a_sync_external_during_the_unwind_is_recorded_not_an_abort() {
    const ENV: &str = "ASSAY_TEST_LEASE_DROP";
    if std::env::var_os(ENV).is_some() {
        // The action's call times out (2); the guard's call, made during the unwind, draws 0.
        let v = one(&[2, 0], |c| {
            let w = c.world();
            w.faults("Clock");
            let r = w.run(async {
                let _lease = Lease(&w);
                stamp(&w)
            })?;
            ensure(r.is_none(), || format!("{r:?}"))?;
            let n = w.calls::<StampCall>("Clock.stamp").len();
            ensure(n == 2, || format!("expected both calls recorded, got {n}"))
        });
        assert_eq!(v.status, Status::Holds, "{v}");
        return;
    }
    let (ok, err) = rerun("a_destructor_that_calls_a_sync_external_during_the_unwind_is_recorded_not_an_abort", ENV);
    assert!(ok, "the child aborted or failed: {err}");
}

#[test]
fn a_swallowed_marker_followed_by_a_poisoned_lock_is_caught_not_inconclusive() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let lock = std::sync::Arc::new(std::sync::Mutex::new(0));
        let l = lock.clone();
        let _ = w.run(async {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _g = l.lock().unwrap();
                stamp(&w)
            }));
            if r.is_err() {
                *l.lock().unwrap() += 1; // PoisonError: the unwind poisoned it
            }
        })?;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let m = v.counterexample.unwrap().message;
    assert!(m.contains("subject caught assay's timeout unwind"), "{m}");
}

#[test]
fn a_swallowed_marker_outside_run_is_caught() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stamp(&w)));
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let m = v.counterexample.unwrap().message;
    assert!(m.contains("subject caught assay's timeout unwind"), "{m}");
}

#[test]
fn a_destructor_cut_short_after_a_crash_still_restarts_the_world() {
    // The crash point, then the action's call, then the guard's call during the drop after the crash.
    let v = one(&[1, 0, 0, 0], |c| {
        let w = c.world();
        w.faults("Clock");
        w.crash()?;
        let r = w.run(async {
            let _lease = Lease(&w);
            stamp(&w)
        })?;
        ensure(r.is_none(), || format!("{r:?}"))?;
        let again = w.run(async {
            assay_runtime::world::yield_now().await;
            3
        })?;
        ensure(again == Some(3), || format!("the world wasn't restarted: {again:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn a_synchronous_call_outside_run_that_is_cut_short_says_why() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let _ = stamp(&w);
        Ok(())
    });
    let r = v.reason.clone().unwrap_or_default();
    assert!(r.contains("outside an action"), "{v} / {r}");
}

#[test]
fn a_real_poisoning_is_failed_even_when_an_unrelated_call_was_cut_short_earlier() {
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let r = w.run(async { stamp(&w) })?; // an unrelated cut
        ensure(r.is_none(), || format!("{r:?}"))?;
        let lock = std::sync::Arc::new(std::sync::Mutex::new(0));
        let l = lock.clone();
        w.run(async move {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let _g = l.lock().unwrap();
                panic!("a real bug");
            }));
            *l.lock().unwrap() += 1;
        })?;
        Ok(())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
}

#[test]
fn the_inconclusive_reason_is_shown_on_a_holds_verdict_too() {
    let mut cfg = Config::gate("t", "sync", "rust");
    cfg.cases = 60;
    let v = check("sync", &cfg, |c| {
        let w = c.world();
        w.faults("Clock");
        let lock = std::sync::Arc::new(std::sync::Mutex::new(0));
        let l = lock.clone();
        let w2 = w.clone();
        let r = w.run(async move {
            let _g = l.lock().unwrap();
            stamp(&w2)
        })?;
        if r.is_none() {
            let again = lock.clone();
            w.run(async move {
                *again.lock().unwrap() += 1;
            })?;
        }
        Ok(())
    });
    assert!(v.inconclusive > 0, "{v}");
    assert_ne!(v.status, Status::Violated, "{v}");
    let r = v.reason.clone().unwrap_or_default();
    assert!(r.contains("poisoned by assay's cut-short"), "{v}");
}

#[test]
fn a_swallowed_marker_followed_by_a_failing_check_is_caught_not_the_checks_verdict() {
    // N2': the body returns `Err` (a failed `ensure`) after the subject swallowed the marker.
    let v = one(&[2], |c| {
        let w = c.world();
        w.faults("Clock");
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| stamp(&w)));
        ensure(r.is_ok(), || "the fallback value was wrong".to_string())
    });
    assert_eq!(v.status, Status::Violated, "{v}");
    let m = v.counterexample.unwrap().message;
    assert!(m.contains("subject caught assay's timeout unwind"), "{m}");
}

#[test]
fn a_poisoned_lock_with_nothing_counted_by_the_hook_is_failed_not_inconclusive() {
    // N9: someone replaced the panic hook, so the PoisonError panic isn't counted: fail closed.
    const ENV: &str = "ASSAY_TEST_HOOK_REPLACED";
    if std::env::var_os(ENV).is_some() {
        let poison = |c: &mut Case| {
            let w = c.world();
            w.faults("Clock");
            let lock = std::sync::Arc::new(std::sync::Mutex::new(0));
            let l = lock.clone();
            let w2 = w.clone();
            let r = w.run(async move {
                let _g = l.lock().unwrap();
                stamp(&w2)
            })?;
            ensure(r.is_none(), || format!("{r:?}"))?;
            drop(lock.lock().unwrap());
            Ok(())
        };
        // First, a run with assay's hook installed: the mask applies (exactly one panic counted).
        let v = one(&[2], poison);
        assert_eq!(v.status, Status::Vacuous, "{v}");
        let reason = v.reason.clone().unwrap_or_default();
        assert!(reason.contains("thread the subject spawned"), "{v} / {reason}");
        // Now replace the hook: the count stays at 0 and the case must fail.
        std::panic::set_hook(Box::new(|_| {}));
        let v = one(&[2], poison);
        assert_eq!(v.status, Status::Violated, "{v}");
        return;
    }
    let (ok, err) = rerun("a_poisoned_lock_with_nothing_counted_by_the_hook_is_failed_not_inconclusive", ENV);
    assert!(ok, "the child failed: {err}");
}

#[test]
fn a_hung_flag_does_not_outlive_a_crash_in_the_destructor_of_a_timed_out_call() {
    // N8 case 1: a sync timeout; the guard's call during the unwind is the crash point.
    let v = one(&[2, 2, 0, 0], |c| {
        let w = c.world();
        w.faults("Clock");
        w.crash()?;
        let r = w.run(async {
            let _lease = Lease(&w);
            stamp(&w)
        })?;
        ensure(r.is_none(), || format!("{r:?}"))?;
        let again = w.run(async {
            assay_runtime::world::yield_now().await;
            3
        })?;
        ensure(again == Some(3), || format!("a stale timeout cancelled the next action: {again:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}

#[test]
fn a_destructor_timing_out_while_an_async_timeout_drops_the_action_leaves_no_stale_hang() {
    // N8 case 2 / N4: the action's async call times out (2, its response 0), and `drop_action` drops a live guard
    // whose own synchronous call times out too: that cut is caught there, with no `hung` left.
    let v = one(&[2, 0, 2], |c| {
        let w = c.world();
        w.faults("Payments");
        w.faults("Clock");
        let pay = FakePayments(w.clone());
        let r = w.run(async {
            let _lease = Lease(&w);
            pay.charge(1, "k").await
        })?;
        ensure(r.is_none(), || format!("{r:?}"))?;
        let again = w.run(async {
            assay_runtime::world::yield_now().await;
            3
        })?;
        ensure(again == Some(3), || format!("a stale timeout cancelled the next action: {again:?}"))
    });
    assert_eq!(v.status, Status::Holds, "{v}");
}
