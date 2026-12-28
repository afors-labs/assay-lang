//! An implementation of `examples/concurrency/inventory.assay`: a sharded inventory, shared
//! between threads, and the one-at-a-time model it must be linearizable against; and a queue
//! of events that delivers each at least once, in order per key, through receives that may be
//! dropped part way.
//!
//! The types and the component shapes come from `assay emit rust --stubs`. The locks are
//! shuttle's under `--features shuttle`, so the emitted linearizability test can switch
//! threads inside an operation, not only between operations.

use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::future::Future;
use std::pin::Pin;
use std::task::{Context, Poll};

#[cfg(feature = "shuttle")]
use shuttle::sync::Mutex;
#[cfg(not(feature = "shuttle"))]
use std::sync::Mutex;

/// An event's payload.
#[derive(Clone, Debug, PartialEq)]
pub struct Event {
    pub body: String,
}

/// Why a reservation was refused: there's less in stock than was asked for.
#[derive(Clone, Debug, PartialEq)]
pub struct OutOfStock;

#[allow(async_fn_in_trait)]
pub trait Events {
    async fn publish(&self, key: &str, e: &Event);
    /// The next event and its key; waits until there is one.
    async fn next(&self) -> (String, Event);
}

pub trait Inventory {
    fn available(&self, sku: &str) -> i64;
    /// Atomic check-and-act, so callers never check `available` first.
    fn reserve(&self, sku: &str, qty: u32) -> Result<(), OutOfStock>;
    fn release(&self, sku: &str, qty: u32);
}

pub trait Reduce {
    fn par_sum(&self, xs: &[f64], threads: u32) -> f64;
}

/// The sequential model: one map, one caller at a time.
#[derive(Debug, Default)]
pub struct SimpleInventory {
    stock: RefCell<BTreeMap<String, i64>>,
}

impl Inventory for SimpleInventory {
    fn available(&self, sku: &str) -> i64 {
        self.stock.borrow().get(sku).copied().unwrap_or(0)
    }
    fn reserve(&self, sku: &str, qty: u32) -> Result<(), OutOfStock> {
        let mut s = self.stock.borrow_mut();
        let have = s.entry(sku.to_string()).or_insert(0);
        if *have < qty as i64 {
            return Err(OutOfStock);
        }
        *have -= qty as i64;
        Ok(())
    }
    fn release(&self, sku: &str, qty: u32) {
        *self.stock.borrow_mut().entry(sku.to_string()).or_insert(0) += qty as i64;
    }
}

/// The most shards a `ShardedInventory` takes (`@range(1..=64)` in the spec).
const MAX_SHARDS: usize = 64;

/// Stock split across `shards` locks by SKU, so reservations of different SKUs rarely wait on
/// each other.
#[derive(Debug)]
pub struct ShardedInventory {
    pub shards: u32,
    locks: Vec<Mutex<BTreeMap<String, i64>>>,
}

impl Default for ShardedInventory {
    fn default() -> Self {
        ShardedInventory { shards: 1, locks: (0..MAX_SHARDS).map(|_| Mutex::new(BTreeMap::new())).collect() }
    }
}

impl ShardedInventory {
    fn shard(&self, sku: &str) -> &Mutex<BTreeMap<String, i64>> {
        let n = (self.shards as usize).clamp(1, MAX_SHARDS);
        let h = sku.bytes().fold(0usize, |h, b| h.wrapping_mul(31).wrapping_add(b as usize));
        &self.locks[h % n]
    }
}

impl Inventory for ShardedInventory {
    fn available(&self, sku: &str) -> i64 {
        self.shard(sku).lock().unwrap().get(sku).copied().unwrap_or(0)
    }
    fn reserve(&self, sku: &str, qty: u32) -> Result<(), OutOfStock> {
        let mut s = self.shard(sku).lock().unwrap();
        let have = s.entry(sku.to_string()).or_insert(0);
        if *have < qty as i64 {
            return Err(OutOfStock);
        }
        *have -= qty as i64;
        Ok(())
    }
    fn release(&self, sku: &str, qty: u32) {
        *self.shard(sku).lock().unwrap().entry(sku.to_string()).or_insert(0) += qty as i64;
    }
}

/// A queue in memory, one per subscriber: events go out in the order they were published.
#[derive(Debug, Default)]
pub struct QueueEvents {
    queue: RefCell<VecDeque<(String, Event)>>,
}

impl Events for QueueEvents {
    async fn publish(&self, key: &str, e: &Event) {
        self.queue.borrow_mut().push_back((key.to_string(), e.clone()));
    }
    async fn next(&self) -> (String, Event) {
        // Takes the event in the same step that returns it, so a receive dropped while it
        // waits has taken nothing (`@cancel_safe`).
        loop {
            if let Some(m) = self.queue.borrow_mut().pop_front() {
                return m;
            }
            YieldNow(false).await;
        }
    }
}

/// Lets whatever runs this go on to other work, once.
struct YieldNow(bool);

impl Future for YieldNow {
    type Output = ();
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if self.0 {
            return Poll::Ready(());
        }
        self.0 = true;
        cx.waker().wake_by_ref();
        Poll::Pending
    }
}
