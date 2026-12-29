//! Planted for `assay draft --from-code`: what it writes, and what it leaves out.

use std::time::Duration;

pub mod net;

/// A type macro whose literal holds a line break and a `rules` block: echoed into a comment
/// it must stay inside the comment.
macro_rules! sneaky {
    ($s:literal) => {
        u8
    };
}
mod hidden;

pub use hidden::Exported;

/// A tuple struct has no named fields.
#[derive(Clone, Debug)]
pub struct Meters(pub f64, pub u32);

#[derive(Clone, Debug)]
pub struct Job {
    pub name: String,
    pub retries: u32,
    pub timeout: Duration,
    pub tags: Vec<String>,
    pub cache: std::sync::Arc<std::sync::Mutex<Vec<u8>>>,
    pub is: bool,
    pub injected: sneaky!("
rules Injected {
    effects net
}
//"),
    secret: String,
}

#[derive(Clone, Debug)]
pub enum Outcome {
    Done,
    Failed(String),
    Retry { after: u32, reason: String },
    Weighted(std::rc::Rc<u8>),
}

/// No `Clone` or `Debug`: the tests could not copy or print one.
pub struct Handle {
    pub id: u64,
}

/// A generic trait: no spelling in the spec.
pub trait Store<K: std::hash::Hash + Eq, V> {
    fn get(&self, key: &K) -> Option<V>;
}

pub trait Queue {
    fn len(&self) -> u32;
    fn push(&self, item: &str, priority: u32) -> bool;
    fn drain(&mut self) -> Vec<String>;
    fn take(&self, item: String);
    fn describe<T: std::fmt::Debug>(&self, x: T) -> String;
    fn make() -> Self
    where
        Self: Sized;
}

pub type Count = u32;

pub fn plan(job: &Job) -> Outcome {
    Outcome::Retry { after: job.retries, reason: job.name.clone() }
}

pub fn spawn_all(jobs: Vec<Job>, label: impl Into<String>) -> usize {
    jobs.len() + label.into().len()
}

pub(crate) fn internal() {}

fn private() {}

struct Private;

pub(crate) struct Crate;

#[cfg(test)]
mod tests {
    pub fn t() {}
}
