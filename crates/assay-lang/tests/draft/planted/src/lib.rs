//! Planted for `assay draft --from-code`: what it writes, and what it leaves out.

use std::time::Duration;

pub mod net;

/// Named like a built-in type of the spec.
pub mod list {
    pub fn size(items: &[String]) -> u32 {
        items.len() as u32
    }
}

/// A type macro whose literal holds a line break and a `rules` block: echoed into a comment
/// it must stay inside the comment.
macro_rules! sneaky {
    ($s:literal) => {
        u8
    };
}
mod hidden;

#[path = "other/renamed.rs"]
pub mod pathed;

/// Compiled out, with no file: the draft says it didn't read it.
#[cfg(any())]
pub mod ghost;

pub use hidden::Exported;

/// Re-exported in four more ways than the root's own name, each of which makes a private
/// module's items public (D2 of the #4 review).
mod internal {
    #[derive(Clone, Debug)]
    pub struct Thing {
        pub n: i64,
    }
    #[derive(Clone, Debug)]
    pub struct Buried {
        pub n: i64,
    }
}
/// In a `pub` module that is not the root.
pub mod api {
    pub use crate::internal::Thing;
}

mod origin {
    #[derive(Clone, Debug)]
    pub struct Original {
        pub n: i64,
    }
}
/// Renamed at the root.
pub use origin::Original as Public;

mod bulk {
    #[derive(Clone, Debug)]
    pub struct Globbed {
        pub n: i64,
    }
}
/// A glob through `self`.
pub use self::bulk::*;

mod shelter {
    pub mod behind {
        #[derive(Clone, Debug)]
        pub struct Faced {
            pub n: i64,
        }
        pub fn faced_fn(n: i64) -> i64 {
            n
        }
    }
}
/// The (`pub`) module itself, under another name: Rust refuses a private one.
pub use shelter::behind as facade;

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
    pub r#type: String,
    pub naïve: u8,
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

/// Closed in Rust terms, but another crate can't build one.
#[derive(Clone, Debug)]
#[non_exhaustive]
pub struct Settings {
    pub verbose: bool,
}

/// A raw identifier and a non-ASCII name each way.
#[derive(Clone, Debug)]
pub enum Kind {
    Plain,
    Naïve,
    r#match,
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

pub fn r#loop(r#in: u32) -> u32 {
    r#in
}

pub fn café() {}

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
