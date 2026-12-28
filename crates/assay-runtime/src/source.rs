//! Where every generated value comes from: a sequence of choices.
//!
//! A generator never sees a random number directly. It asks its [`Source`] for a choice in
//! `0..n`, and maps smaller choices to simpler values (choice 0 is the simplest). A case is
//! then fully described by the choices it made, which is what makes cases replayable and
//! shrinking generic: the shrinker makes the choice sequence shorter or smaller and replays
//! it, whatever types were built from it.

/// SplitMix64: small, fast and fully specified, so a seed means the same values on every
/// platform and toolchain. Changing it changes [`crate::GEN_VERSION`].
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform in `0..n` (`n >= 1`), without modulo bias.
    pub fn below(&mut self, n: u64) -> u64 {
        if n <= 1 {
            return 0;
        }
        let zone = u64::MAX - u64::MAX % n;
        loop {
            let x = self.next_u64();
            if x < zone {
                return x % n;
            }
        }
    }
}

/// How a source makes its choices.
#[derive(Clone, Debug)]
pub(crate) enum Mode {
    /// Edge-case phase, case `i`: every generator takes its `i`-th edge (wrapping).
    Edge(u64),
    /// Random phase.
    Random(Rng),
    /// Replays recorded choices; past the end, every choice is 0 (the simplest).
    Replay(Vec<u64>),
}

/// Which phase a draw is in, for generators that pick values themselves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// The edge phase, case `i`.
    Edge(u64),
    Random,
    Replay,
}

/// The draw ran past the case's choice limit. The case is abandoned, not failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Overrun;

/// The choices of one case.
///
/// Whatever picks a value (an edge catalogue, a random sample or a replay), the source
/// records the value's **canonical choices**: the ones that decode back to it. So a case
/// found from an edge replays, and shrinks, like any other.
#[derive(Clone, Debug)]
pub struct Source {
    mode: Mode,
    limit: usize,
    /// The choices actually used, after clamping: replaying them gives the same case.
    pub(crate) record: Vec<u64>,
    /// The largest edge catalogue drawn from in this case (edge phase bookkeeping).
    pub(crate) edge_span: u64,
}

/// Choices per case before a case is abandoned as an overrun.
pub const MAX_CHOICES: usize = 8 * 1024;

/// `c` limited to `0..n`; `n == u64::MAX` means any `u64`.
fn clamp(c: u64, n: u64) -> u64 {
    if n == u64::MAX {
        c
    } else {
        c.min(n.max(1) - 1)
    }
}

/// Biased to small values: a bit width is picked uniformly, then a value below it.
/// Generators map small choices to values near the origin, so this favours simple values
/// without excluding any.
pub fn small_sample(r: &mut Rng, n: u64) -> u64 {
    let bits = r.below(65);
    let cap = if bits >= 64 { u64::MAX } else { (1u64 << bits).max(1) };
    r.below(cap.min(n).max(1))
}

impl Source {
    pub(crate) fn new(mode: Mode) -> Source {
        Source { mode, limit: MAX_CHOICES, record: Vec::new(), edge_span: 0 }
    }

    /// A source replaying `choices`, as a test or a repro command would.
    pub fn replay(choices: &[u64]) -> Source {
        Source::new(Mode::Replay(choices.to_vec()))
    }

    /// A source drawing at random from `seed`.
    pub fn random(seed: u64) -> Source {
        Source::new(Mode::Random(Rng::new(seed)))
    }

    /// The choices this case has used so far.
    pub fn choices(&self) -> &[u64] {
        &self.record
    }

    pub fn phase(&self) -> Phase {
        match self.mode {
            Mode::Edge(i) => Phase::Edge(i),
            Mode::Random(_) => Phase::Random,
            Mode::Replay(_) => Phase::Replay,
        }
    }

    /// The random generator, in the random phase.
    pub fn rng(&mut self) -> Option<&mut Rng> {
        match &mut self.mode {
            Mode::Random(r) => Some(r),
            _ => None,
        }
    }

    /// Reads the next choice in `0..n` when replaying; otherwise records 0, the simplest.
    /// `n == u64::MAX` means any `u64`.
    pub fn read(&mut self, n: u64) -> Result<u64, Overrun> {
        let pos = self.record.len();
        let c = match &self.mode {
            Mode::Replay(v) => clamp(v.get(pos).copied().unwrap_or(0), n),
            _ => 0,
        };
        self.write(c)?;
        Ok(c)
    }

    /// Records a choice the generator made itself (a value's canonical encoding).
    pub fn write(&mut self, c: u64) -> Result<(), Overrun> {
        if self.record.len() >= self.limit {
            return Err(Overrun);
        }
        self.record.push(c);
        Ok(())
    }

    /// In the edge phase, which of `len` edges this case takes.
    pub fn edge_index(&mut self, len: usize) -> Option<usize> {
        match self.mode {
            Mode::Edge(i) if len > 0 => {
                self.edge_span = self.edge_span.max(len as u64);
                Some((i % len as u64) as usize)
            }
            _ => None,
        }
    }

    /// In the random phase, one time in eight, a random one of `len` edges.
    pub fn pick_edge(&mut self, len: usize) -> Option<usize> {
        match &mut self.mode {
            Mode::Random(r) if len > 0 => (r.below(8) == 0).then(|| r.below(len as u64) as usize),
            _ => None,
        }
    }

    /// One choice in `0..n`: replayed, taken from `edges` in the edge phase (0 when there
    /// are none), or sampled (sometimes an edge) at random.
    pub fn choose(&mut self, n: u64, edges: &[u64], sample: impl FnOnce(&mut Rng) -> u64) -> Result<u64, Overrun> {
        let n = n.max(1);
        let c = match self.phase() {
            Phase::Replay => return self.read(n),
            Phase::Edge(_) => self.edge_index(edges.len()).map(|k| edges[k]).unwrap_or(0),
            Phase::Random => match self.pick_edge(edges.len()) {
                Some(k) => edges[k],
                None => sample(self.rng().expect("random phase")),
            },
        };
        let c = clamp(c, n);
        self.write(c)?;
        Ok(c)
    }

    /// A choice in `0..n`, uniform when random.
    pub fn choice(&mut self, n: u64) -> Result<u64, Overrun> {
        self.choose(n, &[], |r| r.below(n))
    }

    /// A choice in `0..n`, biased to small values when random ([`small_sample`]).
    pub fn small(&mut self, n: u64) -> Result<u64, Overrun> {
        self.choose(n, &[], |r| small_sample(r, n))
    }

    /// A coin: `false` is the simpler side.
    pub fn flip(&mut self) -> Result<bool, Overrun> {
        Ok(self.choice(2)? == 1)
    }
}

/// FNV-1a, 64-bit: how names become seeds (stable across platforms and toolchains).
pub fn fnv1a(parts: &[&str]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for p in parts {
        for b in p.bytes().chain(std::iter::once(0)) {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// The seed of one entry (reference §12.2): from the run seed, package, entry and binding.
pub fn entry_seed(run_seed: u64, package: &str, entry: &str, binding: &str) -> u64 {
    let mut r = Rng::new(run_seed ^ fnv1a(&[package, entry, binding]));
    r.next_u64()
}
