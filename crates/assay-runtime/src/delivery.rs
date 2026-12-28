//! Delivery, ordering and cancel safety (`@delivery`, `@ordering`, `@cancel_safe`; reference
//! §5.4).
//!
//! A run sends messages from one to three senders at once, each sending its messages in turn;
//! the world's scheduler chooses who goes next at every await point. A message arrives one of
//! two ways:
//! - **`receive:`** ([`check`]): one receiver takes them, alongside the sends. Once every send
//!   has returned, receiving stops when a receive has waited [`IDLE`] polls for nothing;
//! - **`to: X.op`** ([`check_to`]): the component calls the external `X.op`, whose recording
//!   fake may fail or time out (`faults(X)`); a call whose response is `Ok` is an arrival. A
//!   call that times out took effect, but its send never returns.
//!
//! Two messages are the same when their text (their `Debug`) is. Then:
//! - **delivery**: each message whose send returned (and not `Err`) arrives at least once
//!   (`at_least_once`), at most once (`at_most_once`), or both (`exactly_once`); nothing
//!   arrives that wasn't sent, and nothing more often than it was sent, except under
//!   `at_least_once`;
//! - **ordering**: when one send returned before another started, and both are under the same
//!   key (`per_key`) or any keys (`total`), the first arrival of the first comes before the
//!   first arrival of the second;
//! - **cancel safety**: some receives ([`Promise::CancelSafe`]) or sends
//!   ([`Promise::CancelSafeSend`]) are dropped part way, after one or two polls. A dropped call
//!   must be as if it never ran or ran to the end: a dropped receive takes nothing, so delivery
//!   still holds; a dropped send's message arrives whole or not at all, and the other messages
//!   are delivered as the mode says.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

use crate::check::{fail, Stop};
use crate::world::{yield_now, World};

/// `@delivery(mode, …)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    AtMostOnce,
    AtLeastOnce,
    ExactlyOnce,
}

/// `@ordering(order)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Unordered,
    Total,
    PerKey,
}

/// What a run checks.
#[derive(Clone, Copy, Debug)]
pub enum Promise {
    Delivery(Mode),
    Ordering(Order),
    /// Receives are sometimes dropped part way; delivery must still hold.
    CancelSafe(Mode),
    /// Sends are sometimes dropped part way; a dropped send's message arrives whole or not at
    /// all, and delivery holds for the rest.
    CancelSafeSend(Mode),
}

/// Polls a receive may wait for nothing, once every send has returned, before receiving stops.
pub const IDLE: u32 = 16;

struct Sent {
    msg: String,
    key: String,
    start: u64,
    /// `u64::MAX` while the send hasn't returned (and for good, if it never does).
    end: u64,
    /// Returned, and not `Err`: its message must arrive.
    taken: bool,
}

/// What a run records, shared by its tasks.
#[derive(Default)]
struct Log {
    clock: Cell<u64>,
    sent: RefCell<Vec<Sent>>,
    got: RefCell<Vec<(u64, String)>>,
    /// Senders still sending.
    busy: Cell<usize>,
    dropped: Cell<u32>,
}

impl Log {
    fn tick(&self) -> u64 {
        let t = self.clock.get();
        self.clock.set(t + 1);
        t
    }
}

/// One sender's task: each message in turn, dropped part way when `cancel` says so.
fn sender<'a, M, S, SF>(
    w: &'a World,
    log: &'a Log,
    ms: Vec<M>,
    key: fn(&M) -> String,
    show: &'a dyn Fn(&M) -> String,
    send: &'a S,
    cancel: bool,
) -> Pin<Box<dyn Future<Output = ()> + 'a>>
where
    M: 'a,
    S: Fn(M) -> SF,
    SF: Future<Output = bool> + 'a,
{
    Box::pin(async move {
        for m in ms {
            let (msg, key) = (show(&m), key(&m));
            let i = {
                let mut sent = log.sent.borrow_mut();
                sent.push(Sent { msg, key, start: log.tick(), end: u64::MAX, taken: false });
                sent.len() - 1
            };
            let cancel_at = if cancel { w.cancel_point() } else { None };
            match (Cut { w, fut: Box::pin(send(m)), busy: None, pending: 0, idle: 0, cancel_at }).await {
                Outcome::Done(taken) => {
                    let end = log.tick();
                    let mut sent = log.sent.borrow_mut();
                    sent[i].end = end;
                    sent[i].taken = taken;
                }
                Outcome::Dropped => log.dropped.set(log.dropped.get() + 1),
                Outcome::Idle => unreachable!("a send isn't stopped for idling"),
            }
            yield_now().await;
        }
        log.busy.set(log.busy.get() - 1);
    })
}

/// Runs the senders (and `receiver`, if any) to their end in `w`.
#[allow(clippy::too_many_arguments)]
fn exercise<'a, M, S, SF>(
    w: &'a World,
    log: &'a Log,
    senders: Vec<Vec<M>>,
    key: fn(&M) -> String,
    show: &'a dyn Fn(&M) -> String,
    send: &'a S,
    cancel_sends: bool,
    receiver: Option<Pin<Box<dyn Future<Output = ()> + 'a>>>,
) -> Result<(), Stop>
where
    M: 'a,
    S: Fn(M) -> SF,
    SF: Future<Output = bool> + 'a,
{
    log.busy.set(senders.len());
    let mut tasks: Vec<Pin<Box<dyn Future<Output = ()> + 'a>>> = Vec::new();
    for ms in senders {
        tasks.push(sender(w, log, ms, key, show, send, cancel_sends));
    }
    tasks.extend(receiver);
    if w.run(w.concurrently(tasks))?.is_none() {
        return Err(Stop::Inconclusive);
    }
    Ok(())
}

/// Checks `promise` on what was sent and what arrived.
fn judge(promise: Promise, log: Log, dropped_what: &str) -> Result<(), Stop> {
    let (sent, got) = (log.sent.into_inner(), log.got.into_inner());
    let order: Vec<&str> = got.iter().map(|(_, m)| m.as_str()).collect();
    let mut tail = format!("; arrived, in order: [{}]", order.join(", "));
    if log.dropped.get() > 0 {
        tail.push_str(&format!(" ({} {dropped_what} dropped part way)", log.dropped.get()));
    }
    match promise {
        Promise::Delivery(mode) | Promise::CancelSafe(mode) | Promise::CancelSafeSend(mode) => {
            delivered(mode, &sent, &got).map_err(|e| fail(e + &tail))
        }
        Promise::Ordering(order) => ordered(order, &sent, &got).map_err(|e| fail(e + &tail)),
    }
}

/// `receive:`. Runs `senders` (each a list of messages, sent in turn) against one receiver in
/// `w`, then checks `promise`. `key` gives a message's key as text (for `per_key`); `send`
/// sends one and says whether it was taken (`false` for an `Err`); `receive` takes the next
/// (`None` for an `Err`). A message's text is its `Debug`.
pub fn check<M, S, SF, R, RF, T>(
    w: &World,
    senders: Vec<Vec<M>>,
    key: fn(&M) -> String,
    send: S,
    receive: R,
    promise: Promise,
) -> Result<(), Stop>
where
    M: fmt::Debug,
    S: Fn(M) -> SF,
    SF: Future<Output = bool>,
    R: Fn() -> RF,
    RF: Future<Output = Option<T>>,
    T: fmt::Debug,
{
    let log = Log::default();
    let show = |m: &M| format!("{m:?}");
    {
        let (log, receive) = (&log, &receive);
        let cancel = matches!(promise, Promise::CancelSafe(_));
        let receiver = Box::pin(async move {
            let mut idle = 0;
            loop {
                let cancel_at = if cancel { w.cancel_point() } else { None };
                let r = Cut { w, fut: Box::pin(receive()), busy: Some(&log.busy), pending: 0, idle: 0, cancel_at };
                match r.await {
                    Outcome::Done(Some(v)) => log.got.borrow_mut().push((log.tick(), format!("{v:?}"))),
                    Outcome::Done(None) if log.busy.get() == 0 => {
                        idle += 1;
                        if idle >= IDLE {
                            break;
                        }
                    }
                    Outcome::Done(None) => {}
                    Outcome::Dropped => log.dropped.set(log.dropped.get() + 1),
                    Outcome::Idle => break,
                }
                yield_now().await;
            }
        });
        let cancel_sends = matches!(promise, Promise::CancelSafeSend(_));
        exercise(w, log, senders, key, &show, &send, cancel_sends, Some(receiver))?;
    }
    let what = if matches!(promise, Promise::CancelSafeSend(_)) { "sends" } else { "receives" };
    judge(promise, log, what)
}

/// `to: X.op`. Runs `senders` in `w`, then checks `promise` on what `arrivals` gives: the text
/// of each call to `X.op` that was answered `Ok`, in order (from [`World::calls`]). `show`
/// gives a message's text, built the same way from the send's arguments that `X.op` takes.
pub fn check_to<M, S, SF>(
    w: &World,
    senders: Vec<Vec<M>>,
    key: fn(&M) -> String,
    show: fn(&M) -> String,
    send: S,
    arrivals: &dyn Fn(&World) -> Vec<String>,
    promise: Promise,
) -> Result<(), Stop>
where
    S: Fn(M) -> SF,
    SF: Future<Output = bool>,
{
    let log = Log::default();
    let cancel_sends = matches!(promise, Promise::CancelSafeSend(_));
    exercise(w, &log, senders, key, &show, &send, cancel_sends, None)?;
    log.got.replace(arrivals(w).into_iter().enumerate().map(|(i, m)| (i as u64, m)).collect());
    judge(promise, log, "sends")
}

fn times(n: usize) -> String {
    match n {
        1 => "once".into(),
        2 => "twice".into(),
        n => format!("{n} times"),
    }
}

fn delivered(mode: Mode, sent: &[Sent], got: &[(u64, String)]) -> Result<(), String> {
    // Per message: sends taken, sends tried, and arrivals.
    let mut count: BTreeMap<&str, (usize, usize, usize)> = BTreeMap::new();
    for s in sent {
        let c = count.entry(&s.msg).or_default();
        c.0 += usize::from(s.taken);
        c.1 += 1;
    }
    for (_, m) in got {
        match count.get_mut(m.as_str()) {
            Some(c) => c.2 += 1,
            None => return Err(format!("`{m}` arrived but was never sent")),
        }
    }
    for (m, (taken, tried, arrived)) in count {
        if mode != Mode::AtMostOnce && arrived < taken {
            let how = if mode == Mode::ExactlyOnce { "exactly_once" } else { "at_least_once" };
            let arrived = if arrived == 0 { "never arrived".into() } else { format!("arrived {}", times(arrived)) };
            return Err(format!("`{m}` was sent {} and {arrived}: {how} loses none", times(taken)));
        }
        if mode != Mode::AtLeastOnce && arrived > tried {
            let how = if mode == Mode::ExactlyOnce { "exactly_once" } else { "at_most_once" };
            return Err(format!("`{m}` was sent {} and arrived {}: {how} repeats none", times(tried), times(arrived)));
        }
    }
    Ok(())
}

fn ordered(order: Order, sent: &[Sent], got: &[(u64, String)]) -> Result<(), String> {
    if order == Order::Unordered {
        return Ok(());
    }
    let mut first: BTreeMap<&str, u64> = BTreeMap::new();
    for (t, m) in got {
        first.entry(m.as_str()).or_insert(*t);
    }
    // A message sent more than once can't say which send an arrival is from: left out.
    let mut tried: BTreeMap<&str, usize> = BTreeMap::new();
    for s in sent {
        *tried.entry(&s.msg).or_default() += 1;
    }
    let one: Vec<&Sent> = sent.iter().filter(|s| tried[s.msg.as_str()] == 1).collect();
    for a in &one {
        for b in &one {
            if a.end >= b.start || (order == Order::PerKey && a.key != b.key) {
                continue;
            }
            if let (Some(ta), Some(tb)) = (first.get(a.msg.as_str()), first.get(b.msg.as_str())) {
                if tb < ta {
                    let under =
                        if order == Order::PerKey { format!(", both under key {}", a.key) } else { String::new() };
                    return Err(format!("`{}` arrived before `{}`, though it was sent after it{under}", b.msg, a.msg));
                }
            }
        }
    }
    Ok(())
}

enum Outcome<T> {
    Done(T),
    Dropped,
    Idle,
}

/// One call: dropped after `cancel_at` pending polls; or, with `busy`, once every send has
/// returned and it has waited [`IDLE`] polls. A call waiting on a response that timed out is
/// left to the scheduler, which stops polling its task.
struct Cut<'a, F> {
    w: &'a World,
    fut: Pin<Box<F>>,
    busy: Option<&'a Cell<usize>>,
    pending: u32,
    idle: u32,
    cancel_at: Option<u32>,
}

impl<F: Future> Future for Cut<'_, F> {
    type Output = Outcome<F::Output>;
    fn poll(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let me = self.get_mut();
        if let Poll::Ready(v) = me.fut.as_mut().poll(cx) {
            return Poll::Ready(Outcome::Done(v));
        }
        if me.w.is_hung() {
            return Poll::Pending;
        }
        me.pending += 1;
        if me.cancel_at == Some(me.pending) {
            return Poll::Ready(Outcome::Dropped);
        }
        if me.busy.is_some_and(|b| b.get() == 0) {
            me.idle += 1;
            if me.idle >= IDLE {
                return Poll::Ready(Outcome::Idle);
            }
        }
        Poll::Pending
    }
}

impl<F> Unpin for Cut<'_, F> {}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(msg: &str, key: &str, start: u64, end: u64) -> Sent {
        Sent { msg: msg.into(), key: key.into(), start, end, taken: true }
    }

    #[test]
    fn modes() {
        let sent = [s("a", "k", 0, 1), s("b", "k", 2, 3)];
        let once = [(4, "a".to_string()), (5, "b".to_string())];
        let lost = [(4, "a".to_string())];
        let twice = [(4, "a".to_string()), (5, "b".to_string()), (6, "a".to_string())];
        for m in [Mode::AtMostOnce, Mode::AtLeastOnce, Mode::ExactlyOnce] {
            assert!(delivered(m, &sent, &once).is_ok());
        }
        assert!(delivered(Mode::AtMostOnce, &sent, &lost).is_ok());
        assert!(delivered(Mode::AtLeastOnce, &sent, &lost).unwrap_err().contains("never arrived"));
        assert!(delivered(Mode::AtLeastOnce, &sent, &twice).is_ok());
        assert!(delivered(Mode::ExactlyOnce, &sent, &twice).unwrap_err().contains("repeats none"));
        assert!(delivered(Mode::AtLeastOnce, &sent, &[(4, "c".into())]).unwrap_err().contains("never sent"));
    }

    #[test]
    fn orders() {
        let sent = [s("a", "k", 0, 1), s("b", "j", 2, 3), s("c", "k", 4, 5)];
        let swapped_keys = [(6, "b".to_string()), (7, "a".to_string()), (8, "c".to_string())];
        let swapped_k = [(6, "c".to_string()), (7, "a".to_string()), (8, "b".to_string())];
        assert!(ordered(Order::PerKey, &sent, &swapped_keys).is_ok());
        assert!(ordered(Order::Total, &sent, &swapped_keys).is_err());
        assert!(ordered(Order::PerKey, &sent, &swapped_k).unwrap_err().contains("key k"));
        // Overlapping sends may arrive either way.
        let overlap = [s("a", "k", 0, 3), s("c", "k", 1, 4)];
        assert!(ordered(Order::Total, &overlap, &[(5, "c".into()), (6, "a".into())]).is_ok());
    }
}
