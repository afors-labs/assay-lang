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
