//! Shrinking: makes a failing case's choice sequence shorter, then smaller, while it still
//! fails. Sequences are compared shortlex (length first, then element by element), so every
//! accepted step is progress and shrinking ends.

use std::cmp::Ordering;

pub(crate) fn shortlex(a: &[u64], b: &[u64]) -> Ordering {
    a.len().cmp(&b.len()).then_with(|| a.cmp(b))
}

struct Shrinker<F> {
    best: Vec<u64>,
    msg: String,
    steps: u32,
    tries: u32,
    budget: u32,
    cand: Vec<u64>,
    run: F,
}

impl<F: FnMut(&[u64]) -> Option<(Vec<u64>, String)>> Shrinker<F> {
    fn exhausted(&self) -> bool {
        self.tries >= self.budget
    }

    fn copy_best(&mut self) {
        self.cand.clear();
        self.cand.extend_from_slice(&self.best);
    }

    fn attempt(&mut self) -> bool {
        if self.exhausted() || shortlex(&self.cand, &self.best) != Ordering::Less {
            return false;
        }
        self.tries += 1;
        match (self.run)(&self.cand) {
            Some((used, m)) if shortlex(&used, &self.best) == Ordering::Less => {
                self.best = used;
                self.msg = m;
                self.steps += 1;
                true
            }
            _ => false,
        }
    }

    fn run(mut self) -> (Vec<u64>, String, u32) {
        loop {
            let before_steps = self.steps;

            // 1. Delete chunks, from the end (later choices are usually less load-bearing).
            for size in [8usize, 4, 2, 1] {
                let mut i = self.best.len().saturating_sub(size) as isize;
                while i >= 0 && !self.exhausted() {
                    let i_u = i as usize;
                    if i_u + size <= self.best.len() {
                        self.cand.clear();
                        self.cand.extend_from_slice(&self.best[..i_u]);
                        self.cand.extend_from_slice(&self.best[i_u + size..]);
                        self.attempt();
                    }
                    i -= 1;
                }
                if self.exhausted() {
                    break;
                }
            }

            // 2. Zero chunks.
            for size in [8usize, 4, 2, 1] {
                let mut i = 0;
                while i + size <= self.best.len() && !self.exhausted() {
                    if self.best[i..i + size].iter().any(|c| *c != 0) {
                        self.copy_best();
                        self.cand[i..i + size].fill(0);
                        self.attempt();
                    }
                    i += 1;
                }
                if self.exhausted() {
                    break;
                }
            }

            // 3. Minimise each choice by binary search: first over every value, then over values
            //    of the same parity, since integer choices alternate sign (+1, -1, +2, …) and a
            //    failure is often monotone only on one side.
            let mut i = 0;
            while i < self.best.len() && !self.exhausted() {
                for stride in [1u64, 2] {
                    if self.exhausted() {
                        break;
                    }
                    let Some(&cur) = self.best.get(i) else { break };
                    let base = cur % stride;
                    let (mut lo, mut hi) = (0u64, cur / stride);
                    while lo < hi && i < self.best.len() && !self.exhausted() {
                        let mid = lo + (hi - lo) / 2;
                        self.copy_best();
                        self.cand[i] = base + mid * stride;
                        if self.attempt() {
                            match self.best.get(i) {
                                Some(&c) if c % stride == base => hi = (c / stride).min(mid),
                                _ => break,
                            }
                        } else {
                            lo = mid + 1;
                        }
                    }
                }
                i += 1;
            }

            // 4. Move value between neighbours: decrement one choice, increment a later one
            //    (sums and orderings shrink this way).
            let mut i = 0;
            while i + 1 < self.best.len() && !self.exhausted() {
                if self.best[i] > 0 {
                    for j in i + 1..(i + 4).min(self.best.len()) {
                        if self.exhausted() {
                            break;
                        }
                        self.copy_best();
                        self.cand[i] -= 1;
                        self.cand[j] = self.cand[j].saturating_add(1);
                        if self.attempt() {
                            break;
                        }
                    }
                }
                i += 1;
            }

            if self.steps == before_steps || self.exhausted() {
                return (self.best, self.msg, self.steps);
            }
        }
    }
}

/// `run` replays a candidate and, if it still fails, returns the choices it actually used
/// and the failure message. Returns the smallest failing sequence found, its message and
/// how many steps were accepted.
pub(crate) fn shrink(
    start: Vec<u64>,
    message: String,
    budget: u32,
    run: impl FnMut(&[u64]) -> Option<(Vec<u64>, String)>,
) -> (Vec<u64>, String, u32) {
    let cand = Vec::with_capacity(start.len());
    Shrinker { best: start, msg: message, steps: 0, tries: 0, budget, cand, run }.run()
}
