//! Stateful laws (reference §8.6): the world the code under test runs in.
//!
//! A world is built fresh for each case. It holds:
//! - a **store**: in-memory tables with transactions, `@key` and `@unique` columns, and the
//!   transitions of every `machine` on a column. A transaction reads a snapshot taken at its
//!   first read, and its commit fails if a row it writes was changed by another commit since
//!   (as in Postgres' `REPEATABLE READ`);
//! - **recording fakes** for externals: every call is recorded, and its response is the one
//!   `given` fixes, or a generated `Ok`, or, under `faults(…)`, a declared `Err` or a timeout
//!   (the call takes effect but its caller never hears back);
//! - a deterministic **scheduler**: `concurrently(…)` runs its actions one step at a time,
//!   choosing which runs next at every await point;
//! - **crash points**: under `crash`, the process stops after one effectful operation (a
//!   commit or a call to an external), loses everything it hadn't committed, restarts and
//!   runs the background components until they're idle.
//!
//! Every schedule, response, fault and crash point is a choice of the case, so a failing case
//! shrinks and replays like any other. Choice 0 is always the plain path: the first action
//! runs to completion first, calls succeed and nothing crashes.
//!
//! Invariants are checked after every effectful operation; `eventually` ones once the
//! background components are idle ([`World::settle`]).

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::pin::Pin;
use std::rc::Rc;
use std::task::{Context, Poll, Waker};

use crate::check::{fail, Stop};
use crate::source::{Overrun, Source};

/// A row of a stored table. The binding writes this for each frame of a store.
pub trait Row: Clone + fmt::Debug + 'static {
    /// The table's name in the spec (`orders`).
    const TABLE: &'static str;
    /// The row's key: its `@key` column, or `id`.
    fn key(&self) -> String;
    /// Its `@unique` columns, as (column, value).
    fn unique(&self) -> Vec<(&'static str, String)> {
        Vec::new()
    }
    /// A column's value as text (an enum's variant by name), for machine transitions.
    fn column(&self, name: &str) -> Option<String>;
}

/// Why a commit failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreError {
    /// Another transaction changed a row this one writes, since this one read.
    Conflict { table: String },
    /// A key or `@unique` column would hold the same value twice.
    Duplicate { table: String, column: String },
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Conflict { table } => write!(f, "a row of `{table}` changed since this transaction read it"),
            StoreError::Duplicate { table, column } => write!(f, "`{table}.{column}` would hold a value twice"),
        }
    }
}

impl std::error::Error for StoreError {}

#[derive(Clone)]
struct Stored {
    row: Rc<dyn Any>,
    text: String,
    unique: Vec<(&'static str, String)>,
    column: fn(&dyn Any, &str) -> Option<String>,
    version: u64,
}

fn column_of<R: Row>(row: &dyn Any, name: &str) -> Option<String> {
    row.downcast_ref::<R>()?.column(name)
}

fn stored<R: Row>(row: R, version: u64) -> Stored {
    Stored { text: format!("{row:?}"), unique: row.unique(), column: column_of::<R>, row: Rc::new(row), version }
}

fn down<R: Row>(s: &Stored) -> Option<R> {
    s.row.downcast_ref::<R>().cloned()
}

type Table = BTreeMap<String, Stored>;
type Tables = BTreeMap<&'static str, Table>;

struct Recorded {
    op: &'static str,
    req: Rc<dyn Any>,
}

type Holds = Rc<dyn Fn(&World) -> Result<(), Stop>>;

#[derive(Clone)]
struct Invariant {
    name: String,
    eventually: bool,
    check: Holds,
}

struct Machine {
    name: String,
    table: &'static str,
    column: String,
    allowed: Vec<(String, String)>,
    starts: Vec<String>,
}

type Step = Rc<dyn Fn() -> Pin<Box<dyn Future<Output = bool>>>>;

struct Inner {
    src: Rc<RefCell<Source>>,
    tables: RefCell<Tables>,
    version: Cell<u64>,
    calls: RefCell<Vec<Recorded>>,
    fixed: RefCell<BTreeMap<&'static str, Rc<dyn Any>>>,
    faulty: RefCell<Vec<String>>,
    crash_at: Cell<u32>,
    effects: Cell<u32>,
    crashed: Cell<bool>,
    hung: Cell<bool>,
    /// Set when a synchronous call raised the cut-short marker; cleared when the world catches it.
    unwinding: Cell<bool>,
    /// Set once a synchronous call has cut an action short in this case (never cleared).
    cut_sync: Cell<bool>,
    error: RefCell<Option<Stop>>,
    invariants: RefCell<Vec<Invariant>>,
    machines: RefCell<Vec<Machine>>,
    workers: RefCell<Vec<(String, Step)>>,
    steps: RefCell<Vec<String>>,
}

/// One case's world. Cheap to clone: clones share it.
#[derive(Clone)]
pub struct World(Rc<Inner>);

/// The steps after which an action that hasn't finished is reported as stuck.
const MAX_POLLS: u32 = 100_000;
/// Rounds of background work after which components that are still busy are reported.
const MAX_ROUNDS: u32 = 64;
/// Steps kept for a report.
const MAX_STEPS: usize = 40;

/// The payload a synchronous call unwinds with when its action is cut short (a timeout, a
/// crash, a stopped case). Private: only [`World::run`] and `concurrently` catch it, and every
/// other panic is re-raised unchanged.
pub(crate) struct CutShort;

thread_local! {
    /// Whether a [`CutShort`] unwind is in flight on this thread (the panic hook reads it).
    static CUTTING: Cell<bool> = const { Cell::new(false) };
}

/// Clears the flag after a case: an unwind that ended in a stopped case isn't in flight any more.
pub(crate) fn clear_cutting() {
    CUTTING.with(|c| c.set(false));
}

/// Whether a [`CutShort`] unwind is in flight: any panic the hook sees now is a second one.
pub(crate) fn cutting() -> bool {
    CUTTING.with(|c| c.get())
}

/// What polling an action under the world gave.
enum Polled<T> {
    Ready(T),
    Pending,
    /// A synchronous call cut the action short: it is dropped, never polled again.
    Cut,
}

const CAUGHT: &str = "the subject caught assay's timeout unwind: a synchronous call that times out, or \
meets a crash, unwinds with a private panic payload; don't catch it (`catch_unwind`, a thread pool or \
`spawn_blocking` that turns a panic into an error) around calls to externals";

impl World {
    pub(crate) fn new(src: Rc<RefCell<Source>>) -> World {
        World(Rc::new(Inner {
            src,
            tables: RefCell::new(Tables::new()),
            version: Cell::new(0),
            calls: RefCell::new(Vec::new()),
            fixed: RefCell::new(BTreeMap::new()),
            faulty: RefCell::new(Vec::new()),
            crash_at: Cell::new(0),
            effects: Cell::new(0),
            crashed: Cell::new(false),
            hung: Cell::new(false),
            unwinding: Cell::new(false),
            cut_sync: Cell::new(false),
            error: RefCell::new(None),
            invariants: RefCell::new(Vec::new()),
            machines: RefCell::new(Vec::new()),
            workers: RefCell::new(Vec::new()),
            steps: RefCell::new(Vec::new()),
        }))
    }

    /// The end of the case: drops what refers back to the world (components held by
    /// workers, invariants) and gives the steps it took.
    pub(crate) fn finish(&self) -> Vec<String> {
        self.0.workers.borrow_mut().clear();
        self.0.invariants.borrow_mut().clear();
        self.0.fixed.borrow_mut().clear();
        std::mem::take(&mut *self.0.steps.borrow_mut())
    }

    fn draw<T>(&self, f: impl FnOnce(&mut Source) -> Result<T, Overrun>) -> Option<T> {
        let r = f(&mut self.0.src.borrow_mut());
        match r {
            Ok(v) => Some(v),
            Err(Overrun) => {
                self.halt(Stop::Overrun);
                None
            }
        }
    }

    /// Before a receive that may be dropped part way (`@cancel_safe`): after how many
    /// pending polls it is dropped, if at all. One receive in three is.
    pub(crate) fn cancel_point(&self) -> Option<u32> {
        match self.draw(|s| s.choose(3, &[], |r| if r.below(3) == 0 { 1 + r.below(2) } else { 0 })) {
            Some(0) | None => None,
            Some(k) => Some(k as u32),
        }
    }

    /// Whether the action being polled waits on a call that timed out.
    pub(crate) fn is_hung(&self) -> bool {
        self.0.hung.get()
    }

    fn halt(&self, s: Stop) {
        self.0.error.borrow_mut().get_or_insert(s);
    }

    fn halted(&self) -> bool {
        self.0.error.borrow().is_some() || self.0.crashed.get()
    }

    fn step(&self, what: String) {
        let mut s = self.0.steps.borrow_mut();
        if s.len() < MAX_STEPS {
            s.push(what);
        } else if s.len() == MAX_STEPS {
            s.push("…".into());
        }
    }

    // ------------------------------------------------------------ set-up

    /// `under faults(X)`: calls to `external`'s operations may return each declared `Err`, or
    /// time out.
    pub fn faults(&self, external: &str) {
        self.0.faulty.borrow_mut().push(external.to_string());
    }

    /// `under crash`: draws the effectful operation after which the process stops (or none).
    pub fn crash(&self) -> Result<(), Stop> {
        let k = self.0.src.borrow_mut().choose(9, &[], |r| if r.below(4) == 0 { 1 + r.below(8) } else { 0 })?;
        self.0.crash_at.set(k as u32);
        Ok(())
    }

    /// `given X.op = v`: every call to `op` (`"Payments.charge"`) returns `response()`.
    pub fn fix<T: 'static>(&self, op: &'static str, response: impl Fn() -> T + 'static) {
        let f: Rc<dyn Fn() -> T> = Rc::new(response);
        self.0.fixed.borrow_mut().insert(op, Rc::new(f));
    }

    /// An invariant, checked after every effectful operation, or (`eventually`) once the
    /// background components are idle.
    pub fn invariant(&self, name: &str, eventually: bool, check: impl Fn(&World) -> Result<(), Stop> + 'static) {
        self.0.invariants.borrow_mut().push(Invariant { name: name.into(), eventually, check: Rc::new(check) });
    }

    /// A machine on `table.column`: every change of the column must be one of `allowed`,
    /// and a new row must start in one of `starts` (any state, if `starts` is empty).
    pub fn machine(&self, name: &str, table: &'static str, column: &str, allowed: &[(&str, &str)], starts: &[&str]) {
        self.0.machines.borrow_mut().push(Machine {
            name: name.into(),
            table,
            column: column.into(),
            allowed: allowed.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect(),
            starts: starts.iter().map(|s| s.to_string()).collect(),
        });
    }

    /// A background component: `step` does one unit of work, and returns `false` when
    /// there was none.
    pub fn worker<F, Fut>(&self, name: &str, step: F)
    where
        F: Fn() -> Fut + 'static,
        Fut: Future<Output = bool> + 'static,
    {
        let f: Step = Rc::new(move || Box::pin(step()));
        self.0.workers.borrow_mut().push((name.into(), f));
    }

    /// The store, for the components under test.
    pub fn db(&self) -> Db {
        Db(self.clone())
    }

    /// Empties the store: before drawing the starting rows again.
    pub fn clear(&self) {
        self.0.tables.borrow_mut().clear();
    }

    /// Starting rows, before anything runs. A row whose key or `@unique` value is already
    /// taken is left out.
    pub fn seed<R: Row>(&self, rows: Vec<R>) {
        let mut tables = self.0.tables.borrow_mut();
        let t = tables.entry(R::TABLE).or_default();
        for r in rows {
            let k = r.key();
            let taken = t.contains_key(&k)
                || r.unique()
                    .iter()
                    .any(|(c, v)| t.values().any(|s| s.unique.iter().any(|(c2, v2)| c2 == c && v2 == v)));
            if !taken {
                t.insert(k, stored(r, 0));
            }
        }
    }

    // ------------------------------------------------------------ reading

    /// The committed rows of a table, in key order.
    pub fn rows<R: Row>(&self) -> Vec<R> {
        let tables = self.0.tables.borrow();
        tables.get(R::TABLE).map(|t| t.values().filter_map(down::<R>).collect()).unwrap_or_default()
    }

    /// The recorded calls to an external's operation (`"Payments.charge"`), in order.
    pub fn calls<Q: Clone + 'static>(&self, op: &str) -> Vec<Q> {
        self.0.calls.borrow().iter().filter(|c| c.op == op).filter_map(|c| c.req.downcast_ref::<Q>().cloned()).collect()
    }

    /// Whether every invariant holds now, `eventually` ones included: for drawing a starting
    /// state the system could be at rest in.
    pub fn holds(&self) -> bool {
        self.check_invariants(true).is_ok()
    }

    /// The stored state, to compare with later (`unchanged`).
    pub fn snapshot(&self) -> Snapshot {
        let tables = self.0.tables.borrow();
        Snapshot(tables.iter().map(|(k, t)| (k.to_string(), t.values().map(|s| s.text.clone()).collect())).collect())
    }

    /// `unchanged(t, …)`: the tables hold what they held at `before`.
    pub fn unchanged(&self, before: &Snapshot, tables: &[&str]) -> bool {
        let now = self.snapshot();
        tables.iter().all(|t| before.0.get(*t).map_or(&[][..], |v| &v[..]) == now.0.get(*t).map_or(&[][..], |v| &v[..]))
    }

    // ------------------------------------------------------------ effects

    fn effect(&self, what: String) {
        let n = self.0.effects.get() + 1;
        self.0.effects.set(n);
        self.step(what);
        if let Err(e) = self.check_invariants(false) {
            self.halt(e);
            return;
        }
        if self.0.crash_at.get() == n {
            self.0.crashed.set(true);
            self.step("crash".into());
        }
    }

    fn check_invariants(&self, all: bool) -> Result<(), Stop> {
        let invs = self.0.invariants.borrow().clone();
        for i in invs.iter().filter(|i| all || !i.eventually) {
            match (i.check)(self) {
                Ok(()) => {}
                Err(Stop::Fail(m)) => {
                    let after = self.0.steps.borrow().last().cloned().unwrap_or_else(|| "the start".into());
                    let when = if i.eventually {
                        "once the background components were idle".to_string()
                    } else {
                        format!("after {after}")
                    };
                    return Err(fail(format!("invariant `{}` broken {when}: {m}", i.name)));
                }
                Err(other) => return Err(other),
            }
        }
        Ok(())
    }

    /// An await point: the scheduler may run another action here.
    async fn pause(&self) {
        Checkpoint(self).await;
        YieldNow(false).await;
        Checkpoint(self).await;
    }

    /// The part of a call both kinds share: draws the outcome and the response, records the call
    /// and its effect. `None` if the case ran out of choices. The flag is whether it timed out.
    fn decide<Q, T>(
        &self,
        op: &'static str,
        record: impl FnOnce(&T) -> Q,
        ok: impl FnOnce(&mut Source) -> Result<T, Overrun>,
        err: impl FnOnce(&mut Source) -> Result<T, Overrun>,
    ) -> Option<(T, bool)>
    where
        Q: fmt::Debug + 'static,
        T: 'static,
    {
        let fixed = self.0.fixed.borrow().get(op).cloned();
        let external = op.split('.').next().unwrap_or(op);
        let faulty = self.0.faulty.borrow().iter().any(|f| f == external);
        // 0: a response, 1: an `Err`, 2: a timeout. A fault one call in four.
        let outcome = if fixed.is_some() || !faulty {
            Some(0)
        } else {
            self.draw(|s| s.choose(3, &[], |r| if r.below(4) == 0 { 1 + r.below(2) } else { 0 }))
        };
        let value = match outcome {
            Some(1) => self.draw(err),
            Some(_) => match &fixed {
                Some(f) => Some(f.downcast_ref::<Rc<dyn Fn() -> T>>().expect("`given` has the operation's type")()),
                None => self.draw(ok),
            },
            None => None,
        }?;
        let req = record(&value);
        let text = format!("{op} {req:?}");
        self.0.calls.borrow_mut().push(Recorded { op, req: Rc::new(req) });
        let timed_out = outcome == Some(2);
        self.effect(if timed_out { format!("{text}, timed out") } else { text });
        Some((value, timed_out))
    }

    /// A call to an external's operation `op` (`"Payments.charge"`). `ok` and `err` generate
    /// the two kinds of response; `record` builds the recorded call from its response. A
    /// call that times out took effect: it is recorded with the response that never
    /// arrived.
    pub async fn call<Q, T>(
        &self,
        op: &'static str,
        record: impl FnOnce(&T) -> Q,
        ok: impl FnOnce(&mut Source) -> Result<T, Overrun>,
        err: impl FnOnce(&mut Source) -> Result<T, Overrun>,
    ) -> T
    where
        Q: fmt::Debug + 'static,
        T: 'static,
    {
        self.refuse_if_caught();
        self.pause().await;
        let Some((value, timed_out)) = self.decide(op, record, ok, err) else {
            // Out of choices: the case stops here.
            Checkpoint(self).await;
            unreachable!("a halted world isn't polled again");
        };
        Checkpoint(self).await;
        if timed_out {
            self.0.hung.set(true);
            std::future::pending::<()>().await;
        }
        value
    }

    /// [`World::call`] for an operation that isn't `async`: the same choices, the same
    /// recording. With no await to stop at, a timeout or a crash cuts the action short by
    /// unwinding (see [`CutShort`]); [`World::run`] and `concurrently` catch it. A synchronous
    /// call is a crash point and a fault point, never a switch point: nothing else runs
    /// during it.
    pub fn call_sync<Q, T>(
        &self,
        op: &'static str,
        record: impl FnOnce(&T) -> Q,
        ok: impl FnOnce(&mut Source) -> Result<T, Overrun>,
        err: impl FnOnce(&mut Source) -> Result<T, Overrun>,
    ) -> T
    where
        Q: fmt::Debug + 'static,
        T: 'static,
    {
        if std::thread::panicking() {
            // A destructor's call during an unwind (assay's cut-short, or a real panic). It is
            // never a caught marker, and there is nothing left to cut: record it and return.
            let Some((value, _)) = self.decide(op, record, ok, err) else {
                eprintln!(
                    "assay: a destructor called a synchronous external while an unwind was in flight, and the \
case ran out of choices there; the process will abort (see §8.6 of the Rust binding)"
                );
                std::process::abort();
            };
            return value;
        }
        self.refuse_if_caught();
        let Some((value, timed_out)) = self.decide(op, record, ok, err) else { self.cut_short() };
        if self.halted() {
            // A crash after the call, or a broken invariant: the caller never sees the response.
            // Checked before the timeout, as on the async path, so a call that is both leaves
            // no `hung` behind the restart.
            self.cut_short();
        }
        if timed_out {
            self.0.hung.set(true);
            self.cut_short();
        }
        value
    }

    /// A call made while the marker is outstanding means the subject caught it and carried on.
    fn refuse_if_caught(&self) {
        if self.0.unwinding.get() {
            self.halt(fail(CAUGHT.to_string()));
            self.cut_short();
        }
    }

    /// Whether the cut-short marker is outstanding: raised, and not yet caught by the world.
    pub(crate) fn unwinding(&self) -> bool {
        self.0.unwinding.get()
    }

    /// Records that the subject swallowed the marker (see [`CAUGHT`]).
    pub(crate) fn caught_marker() -> Stop {
        fail(CAUGHT.to_string())
    }

    /// Whether a synchronous call has cut an action short in this case.
    pub(crate) fn was_cut_short(&self) -> bool {
        self.0.cut_sync.get()
    }

    /// The error the world has stopped on and nothing has taken yet.
    pub(crate) fn take_pending_error(&self) -> Option<Stop> {
        self.0.error.borrow_mut().take()
    }

    fn cut_short(&self) -> ! {
        self.0.unwinding.set(true);
        self.0.cut_sync.set(true);
        CUTTING.with(|c| c.set(true));
        resume_unwind(Box::new(CutShort))
    }

    /// Polls an action once. A [`CutShort`] unwind is caught; any other panic goes on. If the
    /// subject swallowed the marker and the action carried on to its end, that is an error.
    fn poll_guarded<T>(&self, f: impl FnOnce() -> Poll<T>) -> Polled<T> {
        match catch_unwind(AssertUnwindSafe(f)) {
            Ok(Poll::Ready(v)) => {
                if self.0.unwinding.replace(false) {
                    CUTTING.with(|c| c.set(false));
                    self.halt(fail(CAUGHT.to_string()));
                }
                Polled::Ready(v)
            }
            Ok(Poll::Pending) => {
                // The poll returned normally with the marker outstanding: the subject caught
                // it and went on to wait (or to call again).
                if self.0.unwinding.replace(false) {
                    CUTTING.with(|c| c.set(false));
                    self.halt(fail(CAUGHT.to_string()));
                }
                Polled::Pending
            }
            Err(p) if p.is::<CutShort>() => {
                self.0.unwinding.set(false);
                CUTTING.with(|c| c.set(false));
                Polled::Cut
            }
            Err(p) => {
                // A real panic: the process won't abort for it. The marker, if outstanding, stays
                // set so that `run_case` can tell a swallowed marker from an ordinary panic.
                CUTTING.with(|c| c.set(false));
                resume_unwind(p)
            }
        }
    }

    /// Drops an action. A destructor's synchronous call can be cut short (a crash has been
    /// passed): the action is gone either way, so that unwind ends here.
    fn drop_action<T>(&self, action: Pin<Box<T>>)
    where
        T: ?Sized,
    {
        match catch_unwind(AssertUnwindSafe(move || drop(action))) {
            Ok(()) => {}
            Err(p) if p.is::<CutShort>() => {
                self.0.unwinding.set(false);
                CUTTING.with(|c| c.set(false));
                // The cut was a timeout of the destructor's own call: nothing waits on it.
                self.0.hung.set(false);
            }
            Err(p) => resume_unwind(p),
        }
    }

    // ------------------------------------------------------------ running

    /// Runs an action to its end. `None` if it was cut short: the process crashed (and was
    /// restarted), or it waited on a call that timed out. `Err` if an invariant or machine
    /// was broken on the way.
    pub fn run<T>(&self, action: impl Future<Output = T>) -> Result<Option<T>, Stop> {
        let mut action = Box::pin(action);
        let mut cx = Context::from_waker(Waker::noop());
        for _ in 0..MAX_POLLS {
            let p = self.poll_guarded(|| action.as_mut().poll(&mut cx));
            if let Some(e) = self.0.error.borrow_mut().take() {
                self.drop_action(action);
                return Err(e);
            }
            if let Polled::Ready(v) = p {
                self.drop_action(action);
                // A destructor's call may have been the crash point: the action's value stands,
                // but the process is down.
                if self.0.crashed.get() {
                    self.restart()?;
                }
                return Ok(Some(v));
            }
            let cut = matches!(p, Polled::Cut);
            if self.0.crashed.get() {
                self.drop_action(action);
                self.restart()?;
                return Ok(None);
            }
            if self.0.hung.replace(false) {
                self.drop_action(action);
                return Ok(None);
            }
            if cut {
                // Only a stopped case unwinds without one of the above.
                self.drop_action(action);
                return Err(fail("an action was cut short with nothing to cut it".to_string()));
            }
        }
        Err(fail(format!("an action didn't finish in {MAX_POLLS} steps: it waits on something nothing completes")))
    }

    /// `concurrently(a, b, …)`: the actions run interleaved, one step at a time; at every
    /// await point the case chooses which goes next. Each result is `None` if that action
    /// timed out.
    pub fn concurrently<'a, T: 'a>(&self, actions: Vec<Pin<Box<dyn Future<Output = T> + 'a>>>) -> Concurrently<'a, T> {
        let n = actions.len();
        Concurrently {
            w: self.clone(),
            tasks: actions.into_iter().map(Some).collect(),
            hung: vec![false; n],
            out: (0..n).map(|_| None).collect(),
        }
    }

    fn restart(&self) -> Result<(), Stop> {
        self.0.crashed.set(false);
        self.0.hung.set(false);
        self.0.crash_at.set(0);
        self.step("restart".into());
        self.idle()
    }

    /// Runs the background components until none has work left.
    fn idle(&self) -> Result<(), Stop> {
        let workers = self.0.workers.borrow().clone();
        if workers.is_empty() {
            return Ok(());
        }
        for _ in 0..MAX_ROUNDS {
            let mut busy = false;
            for (_, step) in &workers {
                match self.run(step())? {
                    Some(false) => {}
                    Some(true) | None => busy = true,
                }
            }
            if !busy {
                return Ok(());
            }
        }
        let names: Vec<&str> = workers.iter().map(|(n, _)| n.as_str()).collect();
        Err(fail(format!("the background components ({}) were still busy after {MAX_ROUNDS} rounds", names.join(", "))))
    }

    /// The end of a stateful case: the background components run until idle, then every
    /// invariant is checked, `eventually` ones included.
    pub fn settle(&self) -> Result<(), Stop> {
        self.idle()?;
        self.check_invariants(true)
    }
}

/// The state of every table at one point.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot(BTreeMap<String, Vec<String>>);

/// Ready unless the world has stopped (a crash or a broken invariant); then pending for good,
/// since the scheduler polls nothing more.
struct Checkpoint<'w>(&'w World);

impl Future for Checkpoint<'_> {
    type Output = ();
    fn poll(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<()> {
        if self.0.halted() {
            Poll::Pending
        } else {
            Poll::Ready(())
        }
    }
}

/// Lets the scheduler run another action before this one goes on.
pub async fn yield_now() {
    YieldNow(false).await
}

struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            Poll::Ready(())
        } else {
            self.0 = true;
            cx.waker().wake_by_ref();
            Poll::Pending
        }
    }
}

/// See [`World::concurrently`].
pub struct Concurrently<'a, T> {
    w: World,
    tasks: Vec<Option<Pin<Box<dyn Future<Output = T> + 'a>>>>,
    hung: Vec<bool>,
    out: Vec<Option<T>>,
}

impl<T> Unpin for Concurrently<'_, T> {}

impl<T> Future for Concurrently<'_, T> {
    type Output = Vec<Option<T>>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Vec<Option<T>>> {
        let me = self.get_mut();
        let live_count = (0..me.tasks.len()).filter(|&i| me.tasks[i].is_some() && !me.hung[i]).count();
        if live_count > 0 {
            let k = if live_count == 1 {
                0
            } else {
                match me.w.draw(|s| s.choice(live_count as u64)) {
                    Some(k) => k as usize,
                    None => return Poll::Pending,
                }
            };
            let i = (0..me.tasks.len()).filter(|&i| me.tasks[i].is_some() && !me.hung[i]).nth(k).expect("a live task");
            let task = me.tasks[i].as_mut().expect("a live task");
            match me.w.poll_guarded(|| task.as_mut().poll(cx)) {
                Polled::Ready(v) => {
                    me.out[i] = Some(v);
                    me.tasks[i] = None;
                }
                Polled::Pending => {
                    if me.w.0.hung.replace(false) {
                        me.hung[i] = true;
                    }
                }
                Polled::Cut => {
                    // Its action is gone: a timeout leaves it with no result; a crash is handled by `run`.
                    me.tasks[i] = None;
                    me.w.0.hung.set(false);
                }
            }
            if me.w.halted() {
                return Poll::Pending;
            }
        }
        if me.tasks.iter().zip(&me.hung).all(|(t, h)| t.is_none() || *h) {
            // What's left waits on calls that timed out: it is cancelled.
            for t in &mut me.tasks {
                *t = None;
            }
            return Poll::Ready(std::mem::take(&mut me.out));
        }
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}

// ---------------------------------------------------------------- the store

/// A store of the world, as the components under test see it.
#[derive(Clone)]
pub struct Db(World);

impl fmt::Debug for Db {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Db")
    }
}

impl Db {
    pub fn begin(&self) -> Tx {
        Tx { w: self.0.clone(), snap: None, writes: BTreeMap::new() }
    }
}

enum Write {
    Insert(Stored),
    Update(Stored),
    /// A key that was deleted and then re-inserted in the same transaction.
    Replace(Stored),
    Delete,
}

/// A transaction: reads see a snapshot taken at its first read, plus its own writes; writes
/// take effect together at [`Tx::commit`], or not at all.
pub struct Tx {
    w: World,
    snap: Option<Tables>,
    writes: BTreeMap<(&'static str, String), Write>,
}

impl Tx {
    fn snap(&mut self) -> &Tables {
        let w = &self.w;
        self.snap.get_or_insert_with(|| w.0.tables.borrow().clone())
    }

    /// The row with this key, if there is one.
    pub async fn get<R: Row>(&mut self, key: &str) -> Option<R> {
        self.w.pause().await;
        match self.writes.get(&(R::TABLE, key.to_string())) {
            Some(Write::Insert(s) | Write::Update(s) | Write::Replace(s)) => down(s),
            Some(Write::Delete) => None,
            None => self.snap().get(R::TABLE).and_then(|t| t.get(key)).and_then(down),
        }
    }

    /// Every row of the table, in key order.
    pub async fn all<R: Row>(&mut self) -> Vec<R> {
        self.w.pause().await;
        let mut rows: BTreeMap<String, Option<R>> = self
            .snap()
            .get(R::TABLE)
            .map(|t| t.iter().map(|(k, s)| (k.clone(), down(s))).collect())
            .unwrap_or_default();
        for ((t, k), w) in &self.writes {
            if *t == R::TABLE {
                rows.insert(
                    k.clone(),
                    match w {
                        Write::Insert(s) | Write::Update(s) | Write::Replace(s) => down(s),
                        Write::Delete => None,
                    },
                );
            }
        }
        rows.into_values().flatten().collect()
    }

    /// Adds a row. The commit fails if its key is taken by then (unless this transaction
    /// deleted it first).
    pub fn insert<R: Row>(&mut self, row: R) {
        let k = (R::TABLE, row.key());
        let s = stored(row, 0);
        let w = match self.writes.remove(&k) {
            Some(Write::Delete | Write::Replace(_)) => Write::Replace(s),
            _ => Write::Insert(s),
        };
        self.writes.insert(k, w);
    }

    /// Writes a row over the one with its key (or adds it).
    pub fn update<R: Row>(&mut self, row: R) {
        let k = (R::TABLE, row.key());
        let s = stored(row, 0);
        let w = match self.writes.remove(&k) {
            Some(Write::Insert(_)) => Write::Insert(s),
            Some(Write::Delete | Write::Replace(_)) => Write::Replace(s),
            _ => Write::Update(s),
        };
        self.writes.insert(k, w);
    }

    /// Removes the row with this key.
    pub fn delete<R: Row>(&mut self, key: &str) {
        let k = (R::TABLE, key.to_string());
        match self.writes.remove(&k) {
            Some(Write::Insert(_)) => {}
            _ => {
                self.writes.insert(k, Write::Delete);
            }
        }
    }

    /// Applies every write, or none.
    pub async fn commit(mut self) -> Result<(), StoreError> {
        self.w.pause().await;
        if self.writes.is_empty() {
            return Ok(());
        }
        let w = self.w.clone();
        let snap = self.snap.take();
        let r = w.apply(snap.as_ref(), std::mem::take(&mut self.writes));
        match &r {
            Ok(what) => {
                if w.halted() {
                    w.step(format!("commit {what}"));
                } else {
                    w.effect(format!("commit {what}"));
                }
            }
            Err(e) => w.step(format!("commit failed: {e}")),
        }
        Checkpoint(&w).await;
        r.map(|_| ())
    }
}

impl World {
    /// A commit: checks, then applies. Gives a description of the writes.
    fn apply(
        &self,
        snap: Option<&Tables>,
        writes: BTreeMap<(&'static str, String), Write>,
    ) -> Result<String, StoreError> {
        let mut tables = self.0.tables.borrow_mut();
        let version = |ts: &Tables, t: &str, k: &str| ts.get(t).and_then(|x| x.get(k)).map(|s| s.version);
        for ((t, k), w) in &writes {
            let now = version(&tables, t, k);
            match w {
                Write::Insert(_) if now.is_some() => {
                    return Err(StoreError::Duplicate { table: t.to_string(), column: "key".into() })
                }
                Write::Insert(_) => {}
                Write::Update(_) | Write::Replace(_) | Write::Delete => {
                    let then = snap.map_or(now, |s| version(s, t, k));
                    if then != now {
                        return Err(StoreError::Conflict { table: t.to_string() });
                    }
                }
            }
        }
        let v = self.0.version.get() + 1;
        let mut next = tables.clone();
        let mut what = Vec::new();
        let mut broken = None;
        let mut touched: Vec<&'static str> = Vec::new();
        for ((t, k), w) in writes {
            if !touched.contains(&t) {
                touched.push(t);
            }
            let table = next.entry(t).or_default();
            match w {
                Write::Insert(mut s) | Write::Replace(mut s) => {
                    s.version = v;
                    broken = broken.or_else(|| self.start(t, &s));
                    what.push(format!("+{t}[{k}]"));
                    table.insert(k, s);
                }
                Write::Update(mut s) => {
                    s.version = v;
                    if let Some(old) = table.get(&k) {
                        broken = broken.or_else(|| self.transition(t, old, &s));
                    } else {
                        broken = broken.or_else(|| self.start(t, &s));
                    }
                    what.push(format!("~{t}[{k}]"));
                    table.insert(k, s);
                }
                Write::Delete => {
                    what.push(format!("-{t}[{k}]"));
                    table.remove(&k);
                }
            }
        }
        for t in touched {
            let Some(table) = next.get(t) else { continue };
            let mut seen: BTreeMap<(&str, &str), ()> = BTreeMap::new();
            for s in table.values() {
                for (c, val) in &s.unique {
                    if seen.insert((c, val), ()).is_some() {
                        return Err(StoreError::Duplicate { table: t.to_string(), column: c.to_string() });
                    }
                }
            }
        }
        *tables = next;
        self.0.version.set(v);
        drop(tables);
        if let Some(b) = broken {
            self.halt(b);
        }
        Ok(what.join(" "))
    }

    /// A machine's check of one row's change.
    fn transition(&self, table: &str, old: &Stored, new: &Stored) -> Option<Stop> {
        for m in self.0.machines.borrow().iter().filter(|m| m.table == table) {
            let (a, b) = match (state(m, table, old), state(m, table, new)) {
                (Ok(a), Ok(b)) => (a, b),
                (Err(e), _) | (_, Err(e)) => return Some(e),
            };
            if a != b && !m.allowed.iter().any(|(x, y)| *x == a && *y == b) {
                return Some(fail(format!(
                    "`{table}.{}` went from {a} to {b}, which machine `{}` doesn't allow",
                    m.column, m.name
                )));
            }
        }
        None
    }

    /// A machine's check of a new row's state.
    fn start(&self, table: &str, new: &Stored) -> Option<Stop> {
        for m in self.0.machines.borrow().iter().filter(|m| m.table == table) {
            let s = match state(m, table, new) {
                Ok(s) => s,
                Err(e) => return Some(e),
            };
            if !m.starts.is_empty() && !m.starts.contains(&s) {
                return Some(fail(format!(
                    "a new row of `{table}` starts in {s}, but machine `{}` starts in {}",
                    m.name,
                    m.starts.join(" or ")
                )));
            }
        }
        None
    }
}

/// A row's state on a machine's column. A row that doesn't report the column is a binding
/// error (its `Row::column` is missing an arm), not a pass.
fn state(m: &Machine, table: &str, row: &Stored) -> Result<String, Stop> {
    (row.column)(&*row.row, &m.column).ok_or_else(|| {
        fail(format!(
            "a row of `{table}` doesn't report column `{}`, which machine `{}` checks: add it to the row's `Row::column`",
            m.column, m.name
        ))
    })
}
