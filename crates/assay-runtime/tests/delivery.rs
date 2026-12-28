//! Delivery, ordering and cancel safety end to end: a queue in memory holds all three, and a
//! queue with each fault planted is caught by the check for it.

use assay_runtime::delivery::{self, Mode, Order, Promise};
use assay_runtime::gen;
use assay_runtime::world::yield_now;
use assay_runtime::{check, Case, Config, Status, Stop, World};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

#[derive(Clone, Copy, PartialEq)]
enum Fault {
    None,
    /// Takes the message, then awaits before returning it: a drop in between loses it.
    LostOnCancel,
    /// Every third send goes to the front.
    Jumps,
    /// Every third send is dropped.
    Drops,
}

#[derive(Default)]
struct Queue {
    q: RefCell<VecDeque<(String, u32)>>,
    sends: Cell<u32>,
    fault: Cell<Option<u8>>,
}

impl Queue {
    fn fault(&self) -> Fault {
        match self.fault.get() {
            Some(1) => Fault::LostOnCancel,
            Some(2) => Fault::Jumps,
            Some(3) => Fault::Drops,
            _ => Fault::None,
        }
    }

    async fn publish(&self, key: &str, n: u32) {
        let k = self.sends.get() + 1;
        self.sends.set(k);
        yield_now().await;
        let m = (key.to_string(), n);
        match self.fault() {
            Fault::Jumps if k.is_multiple_of(3) => self.q.borrow_mut().push_front(m),
            Fault::Drops if k.is_multiple_of(3) => {}
            _ => self.q.borrow_mut().push_back(m),
        }
    }

    async fn next(&self) -> (String, u32) {
        loop {
            let m = self.q.borrow_mut().pop_front();
            if let Some(m) = m {
                if self.fault() == Fault::LostOnCancel {
                    yield_now().await;
                }
                return m;
            }
            yield_now().await;
        }
    }
}

fn body(fault: Fault, promise: Promise) -> impl FnMut(&mut Case) -> Result<(), Stop> {
    move |case| {
        let w = case.world();
        let mut senders = Vec::new();
        for _ in 0..case.draw(&gen::Int::new(1, 3))? {
            let mut ms = Vec::new();
            for _ in 0..case.draw(&gen::Int::new(1, 4))? {
                ms.push((case.draw(&gen::Id { pool: 2 })?, case.draw(&gen::Int::new(0, 9))? as u32));
            }
            senders.push(ms);
        }
        case.note("senders", &senders);
        let x = Queue::default();
        x.fault.set(Some(fault as u8));
        let x = &x;
        delivery::check(
            &w,
            senders,
            |m| format!("{:?}", m.0),
            |m: (String, u32)| async move {
                x.publish(&m.0, m.1).await;
                true
            },
            || async { Some(x.next().await) },
            promise,
        )
    }
}

fn run(name: &str, fault: Fault, promise: Promise) -> assay_runtime::Verdict {
    let mut cfg = Config::gate("t", name, "rust");
    cfg.corpus = None;
    check(name, &cfg, body(fault, promise))
}

#[test]
fn a_queue_holds_all_three() {
    for p in
        [Promise::Delivery(Mode::ExactlyOnce), Promise::Ordering(Order::Total), Promise::CancelSafe(Mode::ExactlyOnce)]
    {
        let v = run("queue", Fault::None, p);
        assert_eq!(v.status, Status::Holds, "{p:?}: {v}");
    }
}

#[test]
fn each_fault_is_caught_by_its_check() {
    let v = run("drops", Fault::Drops, Promise::Delivery(Mode::AtLeastOnce));
    assert_eq!(v.status, Status::Violated, "{v}");
    assert!(v.counterexample.as_ref().unwrap().message.contains("loses none"), "{v}");
    // Dropping is allowed at most once.
    assert_eq!(run("drops", Fault::Drops, Promise::Delivery(Mode::AtMostOnce)).status, Status::Holds);

    let v = run("jumps", Fault::Jumps, Promise::Ordering(Order::PerKey));
    assert_eq!(v.status, Status::Violated, "{v}");
    assert!(v.counterexample.as_ref().unwrap().message.contains("sent after it"), "{v}");
    // Jumping the queue loses nothing.
    assert_eq!(run("jumps", Fault::Jumps, Promise::Delivery(Mode::ExactlyOnce)).status, Status::Holds);

    let v = run("lost", Fault::LostOnCancel, Promise::CancelSafe(Mode::AtLeastOnce));
    assert_eq!(v.status, Status::Violated, "{v}");
    assert!(v.counterexample.as_ref().unwrap().message.contains("dropped part way"), "{v}");
    // Without drops, it delivers.
    assert_eq!(run("lost", Fault::LostOnCancel, Promise::Delivery(Mode::ExactlyOnce)).status, Status::Holds);
}

// ------------------------------------------------------------------ through an external

/// A recorded call to `Receivers.receive`.
#[derive(Clone, Debug)]
struct ReceiversReceive {
    body: u32,
    ok: bool,
}

/// The external, through the world's recording fake: under `faults`, one call in four fails
/// or times out.
async fn receive(w: &World, body: u32) -> Result<(), u8> {
    w.call(
        "Receivers.receive",
        move |r: &Result<(), u8>| ReceiversReceive { body, ok: r.is_ok() },
        |_| Ok(Ok(())),
        |s| Ok(Err(s.choice(3)? as u8)),
    )
    .await
}

#[derive(Clone, Copy, PartialEq)]
enum HookFault {
    None,
    /// A failed call isn't retried, and the send says it was delivered.
    NoRetry,
    /// Hands a message to the send in flight, which delivers it after its own; a send
    /// dropped part way strands what it was handed.
    Handoff,
}

struct Hooks {
    w: World,
    fault: HookFault,
    busy: Cell<bool>,
    handed: RefCell<Vec<u32>>,
}

impl Hooks {
    async fn attempt(&self, body: u32) -> bool {
        for _ in 0..6 {
            if receive(&self.w, body).await.is_ok() {
                return true;
            }
            if self.fault == HookFault::NoRetry {
                return true;
            }
        }
        false
    }

    async fn deliver(&self, body: u32) -> bool {
        if self.fault != HookFault::Handoff {
            return self.attempt(body).await;
        }
        if self.busy.get() {
            self.handed.borrow_mut().push(body);
            return true;
        }
        self.busy.set(true);
        let ok = self.attempt(body).await;
        loop {
            let next = self.handed.borrow_mut().pop();
            match next {
                Some(b) => {
                    self.attempt(b).await;
                }
                None => break,
            }
        }
        self.busy.set(false);
        ok
    }
}

fn hooks_body(fault: HookFault, faults: bool, promise: Promise) -> impl FnMut(&mut Case) -> Result<(), Stop> {
    move |case| {
        let w = case.world();
        if faults {
            w.faults("Receivers");
        }
        let mut senders = Vec::new();
        for _ in 0..case.draw(&gen::Int::new(1, 3))? {
            let mut ms = Vec::new();
            for _ in 0..case.draw(&gen::Int::new(1, 4))? {
                ms.push(case.draw(&gen::Int::new(0, 9))? as u32);
            }
            senders.push(ms);
        }
        case.note("senders", &senders);
        let x = Hooks { w: w.clone(), fault, busy: Cell::new(false), handed: RefCell::new(Vec::new()) };
        let x = &x;
        delivery::check_to(
            &w,
            senders,
            |m| format!("{m:?}"),
            |m| format!("{m:?}"),
            |m: u32| async move { x.deliver(m).await },
            &|w: &World| {
                w.calls::<ReceiversReceive>("Receivers.receive")
                    .into_iter()
                    .filter(|c| c.ok)
                    .map(|c| format!("{:?}", c.body))
                    .collect()
            },
            promise,
        )
    }
}

fn hooks(name: &str, fault: HookFault, faults: bool, promise: Promise) -> assay_runtime::Verdict {
    let mut cfg = Config::gate("t", name, "rust");
    cfg.corpus = None;
    check(name, &cfg, hooks_body(fault, faults, promise))
}

#[test]
fn delivery_through_an_external_under_faults() {
    for p in [Promise::Delivery(Mode::AtLeastOnce), Promise::CancelSafeSend(Mode::AtLeastOnce)] {
        let v = hooks("retries", HookFault::None, true, p);
        assert_eq!(v.status, Status::Holds, "{p:?}: {v}");
    }
    let v = hooks("no_retry", HookFault::NoRetry, true, Promise::Delivery(Mode::AtLeastOnce));
    assert_eq!(v.status, Status::Violated, "{v}");
    assert!(v.counterexample.as_ref().unwrap().message.contains("never arrived"), "{v}");

    // Without faults or drops, handing off delivers everything.
    assert_eq!(hooks("handoff", HookFault::Handoff, false, Promise::Delivery(Mode::AtLeastOnce)).status, Status::Holds);
    let v = hooks("handoff", HookFault::Handoff, false, Promise::CancelSafeSend(Mode::AtLeastOnce));
    assert_eq!(v.status, Status::Violated, "{v}");
    assert!(v.counterexample.as_ref().unwrap().message.contains("sends dropped part way"), "{v}");
}
