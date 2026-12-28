//! Linearizability (`@concurrency(shared, linearizable: M)`): calls made from several threads
//! at once must give results that some one-at-a-time order of the same calls gives on the
//! sequential model `M`, an order that keeps every call that finished before another started
//! ahead of it (Herlihy and Wing; the search is Wing and Gong's).
//!
//! The calls run on one of two schedulers:
//! - **controlled** (the `shuttle` feature): the threads are shuttle's, and every switch
//!   between them is a choice of the case, so a failure shrinks and replays like any other.
//!   The code under test explores switches inside its operations only where it uses shuttle's
//!   locks and atomics (`shuttle::sync`); with std's, each operation runs whole and only the
//!   order of operations is explored;
//! - **real threads** (otherwise, and in languages with no controlled scheduler): the
//!   operating system interleaves them. The verdict says so, and a failing schedule can't be
//!   replayed (reference §12).

use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use crate::check::{fail, Case, Stop};

/// How the threads of a case were run.
pub const CONTROLLED: &str = "controlled";
/// See [`CONTROLLED`].
pub const REAL: &str = "real";

/// One call as it happened: which thread made it, what it gave, and when it started and
/// ended on a clock all threads share.
#[derive(Clone, Debug)]
struct Event<C> {
    thread: usize,
    call: C,
    result: String,
    start: u64,
    end: u64,
}

/// Checks that `subject` is linearizable against `model` over these calls: `first` runs one
/// call at a time, to build up some state; then each list of `threads` runs in order on a
/// thread of its own, all threads at once. A few schedules are tried, each on a fresh subject
/// from `subject`. `run` makes one call on a subject and gives its result as
/// text (its `Debug`); `run_model` does the same on a model.
pub fn linearizable<S, M, C>(
    case: &mut Case,
    subject: &dyn Fn() -> Arc<S>,
    first: Vec<C>,
    threads: Vec<Vec<C>>,
    run: fn(&S, &C) -> String,
    model: &dyn Fn() -> Box<M>,
    run_model: fn(&M, &C) -> String,
) -> Result<(), Stop>
where
    S: ?Sized + Send + Sync + 'static,
    M: ?Sized + fmt::Debug,
    C: Clone + fmt::Debug + Send + Sync + 'static,
{
    // A few schedules of the same calls: the calls are the costly part to stumble on.
    // In edge mode, choice 0 is deterministic, so running once suffices (and if it fails
    // on schedule 0, replay stops on schedule 0 too).
    let schedules = match case.source().phase() {
        crate::source::Phase::Edge(_) => 1,
        crate::source::Phase::Random | crate::source::Phase::Replay => SCHEDULES,
    };
    for _ in 0..schedules {
        let history = execute(case, subject(), first.clone(), threads.clone(), run)?;
        search(&history, model, run_model)?;
    }
    Ok(())
}

/// The schedules each case tries for its calls.
const SCHEDULES: usize = 4;
/// Maximum explored (done-set, model-state) pairs in `search` before giving up as inconclusive.
const MAX_STATES: usize = 200_000;

/// Runs the threads, on shuttle if the feature is on.
fn execute<S, C>(
    case: &mut Case,
    subject: Arc<S>,
    first: Vec<C>,
    threads: Vec<Vec<C>>,
    run: fn(&S, &C) -> String,
) -> Result<Vec<Event<C>>, Stop>
where
    S: ?Sized + Send + Sync + 'static,
    C: Clone + fmt::Debug + Send + Sync + 'static,
{
    #[cfg(feature = "shuttle")]
    {
        case.set_threads(CONTROLLED);
        controlled::execute(case, subject, first, threads, run)
    }
    #[cfg(not(feature = "shuttle"))]
    {
        case.set_threads(REAL);
        real(subject, first, threads, run)
    }
}

/// The thread label of the calls made one at a time, before the threads start.
const FIRST: usize = usize::MAX;

/// The body of one thread: its calls, each stamped on the shared clock. `pause` is a point
/// where the scheduler may switch to another thread.
fn thread_body<S: ?Sized, C: Clone>(
    t: usize,
    subject: &S,
    calls: &[C],
    run: fn(&S, &C) -> String,
    clock: &AtomicU64,
    out: &Mutex<Vec<Event<C>>>,
    pause: &dyn Fn(),
) {
    for c in calls {
        pause();
        let start = clock.fetch_add(1, Ordering::SeqCst);
        let result = run(subject, c);
        let end = clock.fetch_add(1, Ordering::SeqCst);
        out.lock().unwrap_or_else(|e| e.into_inner()).push(Event { thread: t, call: c.clone(), result, start, end });
        pause();
    }
}

#[cfg(not(feature = "shuttle"))]
fn real<S, C>(
    subject: Arc<S>,
    first: Vec<C>,
    threads: Vec<Vec<C>>,
    run: fn(&S, &C) -> String,
) -> Result<Vec<Event<C>>, Stop>
where
    S: ?Sized + Send + Sync + 'static,
    C: Clone + fmt::Debug + Send + Sync + 'static,
{
    let clock = AtomicU64::new(0);
    let out = Mutex::new(Vec::new());
    let barrier = std::sync::Barrier::new(threads.len());
    let before = catch_unwind(AssertUnwindSafe(|| thread_body(FIRST, &*subject, &first, run, &clock, &out, &|| {})));
    if let Err(p) = before {
        return Err(fail(format!("a call panicked: {}", panic_text(&*p))));
    }
    let panicked = std::thread::scope(|s| {
        let hs: Vec<_> = threads
            .iter()
            .enumerate()
            .map(|(t, calls)| {
                let (subject, clock, out, barrier) = (&*subject, &clock, &out, &barrier);
                s.spawn(move || {
                    barrier.wait();
                    thread_body(t, subject, calls, run, clock, out, &std::thread::yield_now);
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join()).find_map(|r| r.err())
    });
    if let Some(p) = panicked {
        return Err(fail(format!("a call panicked: {}", panic_text(&*p))));
    }
    Ok(out.into_inner().unwrap_or_else(|e| e.into_inner()))
}

#[cfg(feature = "shuttle")]
mod controlled {
    use super::*;
    use crate::source::Source;
    use shuttle::scheduler::{Schedule, Scheduler, Task, TaskId};
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    /// Shuttle's scheduler, taking each switch from the case's choices. Choice 0 keeps the
    /// running thread going, so the plain path runs each thread's calls through.
    struct FromCase {
        src: Rc<RefCell<Source>>,
        started: bool,
        overrun: Rc<Cell<bool>>,
    }

    impl Scheduler for FromCase {
        fn new_execution(&mut self) -> Option<Schedule> {
            if std::mem::replace(&mut self.started, true) {
                None
            } else {
                Some(Schedule::new(0))
            }
        }

        fn next_task(&mut self, runnable: &[&Task], current: Option<TaskId>, _yielding: bool) -> Option<TaskId> {
            let mut ids: Vec<TaskId> = runnable.iter().map(|t| t.id()).collect();
            if let Some(i) = current.and_then(|c| ids.iter().position(|x| *x == c)) {
                let c = ids.remove(i);
                ids.insert(0, c);
            }
            if ids.len() == 1 || self.overrun.get() {
                return Some(ids[0]);
            }
            match self.src.borrow_mut().choice(ids.len() as u64) {
                Ok(k) => Some(ids[k as usize]),
                Err(_) => {
                    self.overrun.set(true);
                    Some(ids[0])
                }
            }
        }

        fn next_u64(&mut self) -> u64 {
            0
        }
    }

    pub(super) fn execute<S, C>(
        case: &mut Case,
        subject: Arc<S>,
        first: Vec<C>,
        threads: Vec<Vec<C>>,
        run: fn(&S, &C) -> String,
    ) -> Result<Vec<Event<C>>, Stop>
    where
        S: ?Sized + Send + Sync + 'static,
        C: Clone + fmt::Debug + Send + Sync + 'static,
    {
        let overrun = Rc::new(Cell::new(false));
        let sched = FromCase { src: case.source_rc(), started: false, overrun: overrun.clone() };
        let out: Arc<Mutex<Vec<Event<C>>>> = Arc::new(Mutex::new(Vec::new()));
        let got = out.clone();
        let r = catch_unwind(AssertUnwindSafe(|| {
            shuttle::Runner::new(sched, shuttle::Config::default()).run(move || {
                let clock = Arc::new(AtomicU64::new(0));
                thread_body(FIRST, &*subject, &first, run, &clock, &out, &|| {});
                let hs: Vec<_> = threads
                    .iter()
                    .cloned()
                    .enumerate()
                    .map(|(t, calls)| {
                        let (subject, clock, out) = (subject.clone(), clock.clone(), out.clone());
                        shuttle::thread::spawn(move || {
                            thread_body(t, &*subject, &calls, run, &clock, &out, &shuttle::thread::yield_now)
                        })
                    })
                    .collect();
                for h in hs {
                    if let Err(p) = h.join() {
                        std::panic::resume_unwind(p);
                    }
                }
            });
        }));
        if overrun.get() {
            return Err(Stop::Overrun);
        }
        if let Err(p) = r {
            let text = panic_text(&*p);
            let what = if text.contains("deadlock") { "the threads deadlocked" } else { "a call panicked" };
            return Err(fail(format!("{what}: {}", text.lines().next().unwrap_or(""))));
        }
        let events = std::mem::take(&mut *got.lock().unwrap_or_else(|e| e.into_inner()));
        Ok(events)
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "a non-text panic".into())
}

/// Searches for an order of the calls that the model agrees with. Memoised on the calls done
/// and the model's state (its `Debug`), so histories of a dozen calls stay cheap.
fn search<M, C>(h: &[Event<C>], model: &dyn Fn() -> Box<M>, run_model: fn(&M, &C) -> String) -> Result<(), Stop>
where
    M: ?Sized + fmt::Debug,
    C: Clone + fmt::Debug,
{
    let n = h.len();
    if n > 64 {
        return Err(Stop::Overrun);
    }
    if n == 0 {
        return Ok(());
    }
    // Precompute which calls must precede each call c (those that finished before c started).
    let mut must_precede = [0u64; 64];
    for c in 0..n {
        let mut mask = 0u64;
        for (d, ev) in h.iter().enumerate() {
            if ev.end < h[c].start {
                mask |= 1u64 << d;
            }
        }
        must_precede[c] = mask;
    }

    // The longest order the model agreed with, and the call that broke it.
    let mut best: (Vec<usize>, Option<(usize, String)>) = (Vec::new(), None);
    let mut seen: std::collections::HashSet<(u64, String)> = std::collections::HashSet::new();
    let replay_and_step = |order: &[usize], next_c: usize| -> Result<(Box<M>, String), String> {
        let m = model();
        for &i in order {
            catch_unwind(AssertUnwindSafe(|| run_model(&*m, &h[i].call))).map_err(|p| panic_text(&*p))?;
        }
        let got = catch_unwind(AssertUnwindSafe(|| run_model(&*m, &h[next_c].call))).map_err(|p| panic_text(&*p))?;
        Ok((m, got))
    };
    let mut stack: Vec<(Vec<usize>, u64)> = vec![(Vec::new(), 0)];
    while let Some((order, done)) = stack.pop() {
        // A call may go next if it isn't done and every call that finished before it started is done.
        for c in (0..n).rev() {
            let bit = 1u64 << c;
            if (done & bit) != 0 || (must_precede[c] & !done) != 0 {
                continue;
            }
            let (m, got) = replay_and_step(&order, c).map_err(|e| fail(format!("the model panicked: {e}")))?;
            if got == h[c].result {
                if order.len() + 1 == n {
                    return Ok(());
                }
                let next_done = done | bit;
                if seen.insert((next_done, format!("{m:?}"))) {
                    if seen.len() > MAX_STATES {
                        return Err(Stop::Inconclusive);
                    }
                    let mut next = Vec::with_capacity(order.len() + 1);
                    next.extend_from_slice(&order);
                    next.push(c);
                    stack.push((next, next_done));
                }
            } else if order.len() >= best.0.len() {
                best = (order.clone(), Some((c, got)));
            }
        }
    }
    Err(fail(report(h, &best)))
}

fn report<C: fmt::Debug>(h: &[Event<C>], best: &(Vec<usize>, Option<(usize, String)>)) -> String {
    let mut s = String::from("no one-at-a-time order of these calls gives these results on the model:");
    let first: Vec<String> =
        h.iter().filter(|e| e.thread == FIRST).map(|e| format!("{:?} → {}", e.call, e.result)).collect();
    if !first.is_empty() {
        s.push_str(&format!("\n      first, one at a time: {}", first.join(", ")));
    }
    let threads = h.iter().map(|e| e.thread).filter(|t| *t != FIRST).max().map_or(0, |t| t + 1);
    for t in 0..threads {
        let calls: Vec<String> = h
            .iter()
            .filter(|e| e.thread == t)
            .map(|e| format!("{:?} → {} [{}–{}]", e.call, e.result, e.start, e.end))
            .collect();
        s.push_str(&format!("\n      thread {}: {}", t + 1, calls.join(", ")));
    }
    if let (order, Some((c, model))) = best {
        let agreed: Vec<String> = order.iter().map(|&i| format!("{:?}", h[i].call)).collect();
        let lead = if agreed.is_empty() { "first".to_string() } else { format!("after {}", agreed.join(", ")) };
        s.push_str(&format!("\n      e.g. {lead}, the model gives {:?} → {model}, not {}", h[*c].call, h[*c].result));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Clone, Debug)]
    enum Op {
        Put(i64),
        Get,
    }

    /// A register: `Get` gives the last `Put`.
    #[derive(Debug, Default)]
    struct Reg(RefCell<i64>);

    fn reg(r: &Reg, c: &Op) -> String {
        match c {
            Op::Put(v) => {
                *r.0.borrow_mut() = *v;
                "()".into()
            }
            Op::Get => format!("{}", r.0.borrow()),
        }
    }

    fn ev(thread: usize, call: Op, result: &str, start: u64, end: u64) -> Event<Op> {
        Event { thread, call, result: result.into(), start, end }
    }

    #[test]
    fn overlapping_calls_may_take_either_order() {
        // Put(1) and Get overlap: Get may see 0 or 1.
        for seen in ["0", "1"] {
            let h = vec![ev(0, Op::Put(1), "()", 0, 3), ev(1, Op::Get, seen, 1, 2)];
            assert!(search(&h, &|| Box::new(Reg::default()), reg).is_ok(), "{seen}");
        }
    }

    #[test]
    fn a_call_that_finished_first_comes_first() {
        // Put(1) ended before Get started, so Get must see 1.
        let h = vec![ev(0, Op::Put(1), "()", 0, 1), ev(1, Op::Get, "0", 2, 3)];
        let e = search(&h, &|| Box::new(Reg::default()), reg).unwrap_err();
        let Stop::Fail(m) = e else { panic!("{e:?}") };
        assert!(m.contains("the model gives Get → 1, not 0"), "{m}");
    }

    #[test]
    fn history_over_64_returns_overrun() {
        let h: Vec<_> = (0..65).map(|i| ev(0, Op::Get, "0", i * 2, i * 2 + 1)).collect();
        assert_eq!(search(&h, &|| Box::new(Reg::default()), reg), Err(Stop::Overrun));
    }
}
