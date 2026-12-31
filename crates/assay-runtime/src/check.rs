//! Running one entry: edge cases, then random cases, shrinking the first failure, and the
//! verdict (reference §8.5, §8.7, §12).

use std::cell::{Cell, RefCell, RefMut};
use std::fmt;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Once;

use crate::gen::Gen;
use crate::record;
use crate::shrink::shrink;
use crate::source::{entry_seed, Mode, Overrun, Rng, Source};
use crate::world::World;

/// Why a case stopped early.
#[derive(Clone, Debug, PartialEq)]
pub enum Stop {
    /// The body is false, the subject panicked, or a used call returned `Err`.
    Fail(String),
    /// A `where` filter rejected the case.
    Reject,
    /// A value built inside the law breaks its type's attributes (§8.5).
    Outside(String),
    /// The case ran past its choice limit.
    Overrun,
    /// The case carries no information (a convergence check whose errors are all at
    /// rounding level). Counts towards vacuity.
    Inconclusive,
}

impl From<Overrun> for Stop {
    fn from(_: Overrun) -> Stop {
        Stop::Overrun
    }
}

pub fn fail(msg: impl Into<String>) -> Stop {
    Stop::Fail(msg.into())
}

/// `Ok` if `cond`, else a failure with `msg()`.
pub fn ensure(cond: bool, msg: impl FnOnce() -> String) -> Result<(), Stop> {
    if cond {
        Ok(())
    } else {
        Err(Stop::Fail(msg()))
    }
}

/// A used call (§7.3): `Ok` gives its value, `Err` fails the case.
pub fn used<T, E: fmt::Debug>(call: &str, r: Result<T, E>) -> Result<T, Stop> {
    r.map_err(|e| Stop::Fail(format!("{call} returned Err({e:?})")))
}

/// `Ok` if `cond`, else the case is rejected (a `where` filter).
pub fn assume(cond: bool) -> Result<(), Stop> {
    if cond {
        Ok(())
    } else {
        Err(Stop::Reject)
    }
}

/// One case: its choices, the inputs it noted for the report, and its discarded actions.
pub struct Case {
    src: Rc<RefCell<Source>>,
    /// The worlds of a stateful law (§8.6), which draw from the same choices.
    worlds: Vec<World>,
    notes: Vec<(String, String)>,
    collect_notes: bool,
    actions_ok: u32,
    actions_err: u32,
    seed: u64,
    planned: u32,
    soft: Option<Soft>,
    /// Whether the seeds of a statistical case gave different estimates ([`crate::stat`]).
    spread: Option<bool>,
    /// How a linearizability case ran its threads ([`crate::lin`]).
    threads: Option<&'static str>,
}

/// A statistical miss: expected now and then, a failure only when too frequent.
#[derive(Clone, Debug)]
struct Soft {
    score: f64,
    limit: SoftLimit,
    message: String,
}

/// How many statistical misses an entry tolerates.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SoftLimit {
    /// At most this many cases.
    Count(u32),
    /// At most this fraction of the cases that ran the body (not rejected, inconclusive …).
    Fraction(f64),
}

impl Case {
    fn new(src: Source, cfg: &Config, collect_notes: bool) -> Case {
        Case {
            src: Rc::new(RefCell::new(src)),
            worlds: Vec::new(),
            notes: Vec::new(),
            collect_notes,
            actions_ok: 0,
            actions_err: 0,
            seed: cfg.seed,
            planned: cfg.cases,
            soft: None,
            spread: None,
            threads: None,
        }
    }

    /// The entry's seed: fixed for every case, for subjects that take seeds.
    pub fn entry_seed(&self) -> u64 {
        self.seed
    }

    /// How many cases the entry runs.
    pub fn planned_cases(&self) -> u32 {
        self.planned
    }

    /// Records a statistical miss of size `score`. The entry is violated if more cases miss
    /// than `limit` allows; the largest miss is then shrunk and reported.
    pub fn soft_fail(&mut self, score: f64, limit: SoftLimit, message: String) {
        self.soft = Some(Soft { score, limit, message });
    }

    /// Records whether a statistical case's seeds gave different estimates. An entry where
    /// none ever did, although some should have, is vacuous.
    pub(crate) fn set_spread(&mut self, spread: bool) {
        self.spread = Some(spread);
    }

    /// Draws a value.
    pub fn draw<G: Gen>(&mut self, g: &G) -> Result<G::Value, Stop> {
        Ok(g.draw(&mut self.src.borrow_mut())?)
    }

    /// Draws a value and notes it under `name` for the counterexample.
    pub fn input<G: Gen>(&mut self, name: &str, g: &G) -> Result<G::Value, Stop>
    where
        G::Value: fmt::Debug,
    {
        let v = g.draw(&mut self.src.borrow_mut())?;
        self.note(name, &v);
        Ok(v)
    }

    pub fn note(&mut self, name: &str, value: &dyn fmt::Debug) {
        if self.collect_notes {
            self.notes.push((name.to_string(), format!("{value:?}")));
        }
    }

    pub fn source(&mut self) -> RefMut<'_, Source> {
        self.src.borrow_mut()
    }

    /// The case's choices, shared with a scheduler that draws from them.
    #[cfg_attr(not(feature = "shuttle"), allow(dead_code))]
    pub(crate) fn source_rc(&self) -> Rc<RefCell<Source>> {
        self.src.clone()
    }

    /// Records how the case ran its threads: [`crate::lin::CONTROLLED`] or [`crate::lin::REAL`].
    pub(crate) fn set_threads(&mut self, how: &'static str) {
        self.threads = Some(how);
    }

    /// A fresh world for a stateful law: an empty store and no recorded calls. Its
    /// schedules, faults and crash points are choices of this case.
    pub fn world(&mut self) -> World {
        let w = World::new(self.src.clone());
        self.worlds.push(w.clone());
        w
    }

    /// An action whose result isn't used (`concurrently` arguments, the left of `then`):
    /// its `Err` doesn't fail the case (§7.3), but it is counted, and an entry where no such
    /// action ever succeeded is vacuous.
    pub fn action<T, E>(&mut self, r: Result<T, E>) {
        match r {
            Ok(_) => self.actions_ok += 1,
            Err(_) => self.actions_err += 1,
        }
    }
}

/// How an entry is run.
#[derive(Clone, Debug)]
pub struct Config {
    /// The spec's package and the binding, which name the entry in records and the corpus.
    pub package: String,
    pub binding: String,
    /// Cases per entry, edge cases included (§8.5: 256).
    pub cases: u32,
    /// The entry's seed (from the run seed, package, entry and binding).
    pub seed: u64,
    /// The run seed it came from, for the repro command.
    pub run_seed: u64,
    pub explore: bool,
    pub max_edge_cases: u32,
    pub shrink_budget: u32,
    /// Replay exactly these choices, once.
    pub replay: Option<Vec<u64>>,
    /// The regression corpus (§12): replayed before the generated cases; explore mode adds
    /// the counterexamples it finds.
    pub corpus: Option<PathBuf>,
    /// Where to write the verdict record, one JSON file per entry.
    pub records: Option<PathBuf>,
}

impl Config {
    /// Gate mode: run seed 0, so every run gives the same verdict.
    pub fn gate(package: &str, entry: &str, binding: &str) -> Config {
        Config {
            package: package.to_string(),
            binding: binding.to_string(),
            cases: 256,
            seed: entry_seed(0, package, entry, binding),
            run_seed: 0,
            explore: false,
            max_edge_cases: 64,
            shrink_budget: 5000,
            replay: None,
            corpus: None,
            records: None,
        }
    }

    /// Gate mode, overridden by the environment: `ASSAY_SEED` (a run seed: explore mode),
    /// `ASSAY_CASES`, `ASSAY_REPLAY` (choices from a report), `ASSAY_CORPUS` (the regression
    /// corpus; by default `assay.regressions` beside the crate's `Cargo.toml`, empty for
    /// none) and `ASSAY_VERDICTS` (a directory for verdict records).
    pub fn from_env(package: &str, entry: &str, binding: &str) -> Config {
        let mut c = Config::gate(package, entry, binding);
        c.corpus = match std::env::var("ASSAY_CORPUS") {
            Ok(p) if p.is_empty() => None,
            Ok(p) => Some(PathBuf::from(p)),
            Err(_) => std::env::var("CARGO_MANIFEST_DIR").ok().map(|d| Path::new(&d).join(record::CORPUS)),
        };
        c.records = std::env::var("ASSAY_VERDICTS").ok().filter(|p| !p.is_empty()).map(PathBuf::from);
        if let Some(s) = std::env::var("ASSAY_SEED").ok().and_then(|s| s.parse().ok()) {
            c.run_seed = s;
            c.seed = entry_seed(s, package, entry, binding);
            c.explore = true;
        }
        if let Some(n) = std::env::var("ASSAY_CASES").ok().and_then(|s| s.parse().ok()) {
            c.cases = n;
        }
        if let Ok(r) = std::env::var("ASSAY_REPLAY") {
            c.replay = parse_choices(&r);
        }
        c
    }
}

/// Choices as `ASSAY_REPLAY` takes them. Replay reads 0 past the end, so trailing zeros are
/// left off.
pub fn format_choices(c: &[u64]) -> String {
    let n = c.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1);
    c[..n].iter().map(|x| x.to_string()).collect::<Vec<_>>().join(".")
}

pub fn parse_choices(s: &str) -> Option<Vec<u64>> {
    if s.trim().is_empty() {
        return Some(Vec::new());
    }
    s.trim().split('.').map(|p| p.parse().ok()).collect()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Holds,
    Violated,
    Vacuous,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Counterexample {
    pub message: String,
    pub inputs: Vec<(String, String)>,
    /// The shrunk choices: `ASSAY_REPLAY` replays them.
    pub choices: String,
    pub shrinks: u32,
    /// Found by replaying the regression corpus.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub from_corpus: bool,
}

/// The record of one entry's run.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Verdict {
    pub package: String,
    pub entry: String,
    pub binding: String,
    pub status: Status,
    pub gen_version: u32,
    pub run_seed: u64,
    pub seed: u64,
    pub mode: &'static str,
    pub cases: u32,
    pub edge_cases: u32,
    pub rejected: u32,
    pub outside: u32,
    pub overruns: u32,
    pub actions_ok: u32,
    pub actions_err: u32,
    pub inconclusive: u32,
    /// Cases replayed from the regression corpus, and those skipped because an older
    /// generator version recorded them.
    pub regressions: u32,
    #[serde(skip_serializing_if = "is_zero")]
    pub stale_regressions: u32,
    /// Cases with a statistical miss, and how many chance allows.
    pub soft_failures: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub soft_limit: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// For linearizability: `controlled` (every switch a choice of the case) or `real`
    /// (the operating system's threads: a failing schedule can't be replayed).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub threads: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub counterexample: Option<Counterexample>,
}

fn is_zero(n: &u32) -> bool {
    *n == 0
}

impl Verdict {
    pub fn json(&self) -> String {
        serde_json::to_string_pretty(self).expect("verdicts serialise")
    }

    /// For `#[test]`s: panics with the report unless the entry holds.
    pub fn assert(&self) {
        if self.status != Status::Holds {
            panic!("\n{self}");
        }
    }
}

impl fmt::Display for Verdict {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = match self.status {
            Status::Holds => "holds",
            Status::Violated => "violated",
            Status::Vacuous => "vacuous",
        };
        let replayed = match self.regressions {
            0 => String::new(),
            n => format!(", {n} from the regression corpus"),
        };
        writeln!(f, "{}: {status} ({} cases, {} edge cases{replayed})", self.entry, self.cases, self.edge_cases)?;
        if self.stale_regressions > 0 {
            writeln!(f, "  {} regression cases skipped: recorded by older generators", self.stale_regressions)?;
        }
        if let Some(r) = &self.reason {
            writeln!(f, "  {r}")?;
        }
        if self.threads == Some(crate::lin::REAL) {
            writeln!(f, "  ran on real threads: their interleavings aren't chosen, so a failure may not replay")?;
        }
        if let Some(c) = &self.counterexample {
            writeln!(f, "  {}", c.message)?;
            if c.from_corpus {
                writeln!(f, "  (a case from the regression corpus)")?;
            }
            for (k, v) in &c.inputs {
                writeln!(f, "    {k} = {v}")?;
            }
            writeln!(f, "  shrunk in {} steps; replay with ASSAY_REPLAY={}", c.shrinks, c.choices)?;
        }
        write!(f, "  seed {} (run seed {}, generators v{})", self.seed, self.run_seed, self.gen_version)
    }
}

// ---------------------------------------------------------------- running

thread_local! {
    static QUIET: Cell<bool> = const { Cell::new(false) };
    /// Panics this thread's hook has seen (assay's own cut-short skips the hook). A global count
    /// would let other tests' panics, running in parallel, change this case's verdict.
    static REAL_PANICS: Cell<u64> = const { Cell::new(0) };
}

/// Panics inside a case are failures, reported once in the verdict: keep the default hook
/// from printing each one (every shrink step may panic).
fn quiet_panics() {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            REAL_PANICS.with(|c| c.set(c.get() + 1));
            if crate::world::cutting() {
                // A panic while assay's cut-short marker is outstanding is either a second panic
                // in a destructor during the unwind (the process aborts) or the subject having
                // caught the marker and panicked later (the case fails as caught): say both.
                eprintln!(
                    "assay: a panic while assay's cut-short marker is outstanding: in a destructor during the \
unwind the process aborts and the case can't be reported (see §8.6 of the Rust binding); otherwise the subject \
caught the marker, and the case fails as caught"
                );
                prev(info);
            } else if !QUIET.with(|q| q.get()) {
                prev(info);
            }
        }));
    });
}

struct Ran {
    result: Result<(), Stop>,
    /// Why the case was inconclusive, when that is worth saying.
    why: Option<String>,
    choices: Vec<u64>,
    edge_span: u64,
    notes: Vec<(String, String)>,
    actions_ok: u32,
    actions_err: u32,
    soft: Option<Soft>,
    spread: Option<bool>,
    threads: Option<&'static str>,
}

impl Ran {
    /// The failure this case shows, hard or (if `soft`) statistical.
    fn failure(&self, soft: bool) -> Option<String> {
        match (&self.result, &self.soft) {
            (Err(Stop::Fail(m)), _) => Some(m.clone()),
            (Ok(()), Some(s)) if soft => Some(s.message.clone()),
            _ => None,
        }
    }
}

/// The text of a panic payload, if it has any.
fn panic_text(p: &Box<dyn std::any::Any + Send>) -> Option<String> {
    p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned())
}

fn run_case<B: FnMut(&mut Case) -> Result<(), Stop>>(
    body: &mut B,
    src: Source,
    cfg: &Config,
    collect_notes: bool,
) -> Ran {
    let mut case = Case::new(src, cfg, collect_notes);
    let panics_before = REAL_PANICS.with(|c| c.get());
    let prev_quiet = QUIET.with(|q| q.replace(true));
    let r = catch_unwind(AssertUnwindSafe(|| body(&mut case)));
    QUIET.with(|q| q.set(prev_quiet));
    crate::world::clear_cutting();
    let pending = if r.is_err() { case.worlds.iter().find_map(|w| w.take_pending_error()) } else { None };
    let cut = case.worlds.iter().any(|w| w.was_cut_short());
    // The marker is still outstanding: the subject swallowed it (outside `run`, or on a panic
    // before its poll returned).
    let swallowed = case.worlds.iter().any(|w| w.unwinding());
    // Real panics the hook saw in this case, not counting assay's own cut-short.
    let real_panics = REAL_PANICS.with(|c| c.get()) - panics_before;
    // The steps a stateful case took, for its report; and the world's references to the
    // components (which refer back to it) are dropped.
    for w in case.worlds.drain(..) {
        let steps = w.finish();
        if case.collect_notes && !steps.is_empty() {
            case.notes.push(("steps".into(), steps.join("; ")));
        }
    }
    let mut why = None;
    let result = match r {
        Ok(_) if swallowed => Err(crate::world::World::caught_marker()),
        Ok(r) => r,
        // A synchronous fake called outside `World::run` (a `then` check, a `where`
        // condition) was cut short: the check has no result, or the world stopped on
        // something that is the real cause.
        Err(p) if p.is::<crate::world::CutShort>() => match pending {
            Some(e) => Err(e),
            None => {
                why = Some(
                    "a synchronous call outside an action (a `then` check, a `where` condition or a constructor) \
was cut short by a timeout or a crash, so the check has no result"
                        .to_string(),
                );
                Err(Stop::Inconclusive)
            }
        },
        Err(_) if swallowed => Err(crate::world::World::caught_marker()),
        // Only a panic can poison a lock here, and a real one fails the case on its own.
        // After a cut-short, a poisoned lock is that unwind's doing, not the subject's.
        // That holds only if no other real panic happened in the case (one that did may have
        // poisoned it): the hook saw the PoisonError panic itself, once. Exactly once: none
        // means someone replaced the hook, so nothing was counted and the mask can't be trusted.
        Err(p) if cut && real_panics == 1 && panic_text(&p).is_some_and(|m| m.contains("PoisonError")) => {
            why = Some(
                "a lock was poisoned by assay's cut-short of a synchronous call (a timeout or crash unwinds the \
action, which a real cancellation or restart doesn't, or by a panic on a thread the subject spawned, \
which assay can't count); the component isn't rebuilt on restart yet"
                    .to_string(),
            );
            Err(Stop::Inconclusive)
        }
        Err(p) => {
            let msg = panic_text(&p).unwrap_or_else(|| "a non-text panic".into());
            Err(Stop::Fail(format!("panicked: {msg}")))
        }
    };
    let (choices, edge_span) = {
        let mut src = case.src.borrow_mut();
        (std::mem::take(&mut src.record), src.edge_span)
    };
    Ran {
        result,
        why,
        choices,
        edge_span,
        notes: case.notes,
        actions_ok: case.actions_ok,
        actions_err: case.actions_err,
        soft: case.soft,
        spread: case.spread,
        threads: case.threads,
    }
}

/// Runs an entry: edge cases first, then random cases, until `cfg.cases` have run or one
/// fails. A failure is shrunk and reported with the inputs it noted.
///
/// Gate and explore runs first replay the entry's cases from the regression corpus. Explore
/// runs add their counterexample to it. With `cfg.records`, the verdict is written there.
pub fn check<B>(entry: &str, cfg: &Config, body: B) -> Verdict
where
    B: FnMut(&mut Case) -> Result<(), Stop>,
{
    let v = run_entry(entry, cfg, body);
    if let (Some(c), true, Some(cx)) = (&cfg.corpus, cfg.explore, &v.counterexample) {
        if !cx.from_corpus {
            if let Err(e) = record::add(c, &v, cx) {
                eprintln!("assay: couldn't add the counterexample to {}: {e}", c.display());
            }
        }
    }
    if let Some(dir) = &cfg.records {
        if let Err(e) = record::write(dir, &v) {
            eprintln!("assay: couldn't write the verdict record to {}: {e}", dir.display());
        }
    }
    v
}

fn run_entry<B>(entry: &str, cfg: &Config, mut body: B) -> Verdict
where
    B: FnMut(&mut Case) -> Result<(), Stop>,
{
    quiet_panics();
    let mut v = Verdict {
        package: cfg.package.clone(),
        entry: entry.to_string(),
        binding: cfg.binding.clone(),
        status: Status::Holds,
        gen_version: crate::GEN_VERSION,
        run_seed: cfg.run_seed,
        seed: cfg.seed,
        mode: if cfg.replay.is_some() {
            "replay"
        } else if cfg.explore {
            "explore"
        } else {
            "gate"
        },
        cases: 0,
        edge_cases: 0,
        rejected: 0,
        outside: 0,
        overruns: 0,
        actions_ok: 0,
        actions_err: 0,
        inconclusive: 0,
        regressions: 0,
        stale_regressions: 0,
        soft_failures: 0,
        soft_limit: None,
        reason: None,
        threads: None,
        counterexample: None,
    };

    let mut failure: Option<(Vec<u64>, String)> = None;
    let mut from_corpus = false;
    // The largest statistical miss so far: its score, choices, and original message; and the tolerance.
    let mut worst: Option<(f64, Vec<u64>, String)> = None;
    let mut limit: Option<SoftLimit> = None;
    // Statistical cases whose seeds disagreed, and those whose seeds all gave one wrong answer.
    let (mut spread, mut no_spread) = (0u32, 0u32);
    let mut why: Option<String> = None;
    let mut tally = |v: &mut Verdict, ran: &Ran| {
        v.cases += 1;
        v.threads = v.threads.or(ran.threads);
        v.actions_ok += ran.actions_ok;
        v.actions_err += ran.actions_err;
        match ran.spread {
            Some(true) => spread += 1,
            Some(false) => no_spread += 1,
            None => {}
        }
        match &ran.result {
            Err(Stop::Reject) => v.rejected += 1,
            Err(Stop::Outside(_)) => v.outside += 1,
            Err(Stop::Overrun) => v.overruns += 1,
            Err(Stop::Inconclusive) => {
                v.inconclusive += 1;
                if why.is_none() {
                    why = ran.why.clone();
                }
            }
            _ => {}
        }
        if let (Ok(()), Some(s)) = (&ran.result, &ran.soft) {
            v.soft_failures += 1;
            limit = Some(s.limit);
            let better = match &worst {
                None => true,
                Some((w, _, _)) => !s.score.is_nan() && (w.is_nan() || s.score > *w),
            };
            if better {
                worst = Some((s.score, ran.choices.clone(), s.message.clone()));
            }
        }
    };

    if let Some(choices) = &cfg.replay {
        // Replay runs the given choices once, without shrinking.
        let ran = run_case(&mut body, Source::replay(choices), cfg, true);
        tally(&mut v, &ran);
        if let Some(message) = ran.failure(true) {
            v.status = Status::Violated;
            v.counterexample = Some(Counterexample {
                message,
                inputs: ran.notes,
                choices: format_choices(&ran.choices),
                shrinks: 0,
                from_corpus: false,
            });
            return v;
        }
    } else {
        // The regression corpus: earlier counterexamples, replayed first.
        if let Some(c) = &cfg.corpus {
            for r in record::load(c, &cfg.package, entry, &cfg.binding) {
                if r.gen_version != crate::GEN_VERSION {
                    v.stale_regressions += 1;
                    continue;
                }
                let Some(choices) = parse_choices(&r.choices) else { continue };
                let ran = run_case(&mut body, Source::replay(&choices), cfg, false);
                tally(&mut v, &ran);
                v.regressions += 1;
                if let Err(Stop::Fail(m)) = &ran.result {
                    failure = Some((ran.choices, m.clone()));
                    from_corpus = true;
                    break;
                }
            }
        }
        // Edge phase: case i takes every leaf's i-th edge, until every catalogue has been
        // walked once.
        let mut span = 1u64;
        let mut i = 0u64;
        while failure.is_none() && i < span && (i as u32) < cfg.max_edge_cases.min(cfg.cases) {
            let ran = run_case(&mut body, Source::new(Mode::Edge(i)), cfg, false);
            span = span.max(ran.edge_span);
            tally(&mut v, &ran);
            v.edge_cases += 1;
            i += 1;
            if let Err(Stop::Fail(m)) = &ran.result {
                failure = Some((ran.choices, m.clone()));
                break;
            }
        }
        // Random phase.
        let mut k = 0u64;
        while failure.is_none() && v.cases < cfg.cases {
            let seed = Rng::new(cfg.seed ^ k.wrapping_mul(0xD1B5_4A32_D192_ED03)).next_u64();
            let ran = run_case(&mut body, Source::random(seed), cfg, false);
            tally(&mut v, &ran);
            k += 1;
            if let Err(Stop::Fail(m)) = &ran.result {
                failure = Some((ran.choices, m.clone()));
            }
        }

        // Too many statistical misses: report the largest, shrunk while it still misses.
        let ran_body = v.cases - v.rejected - v.outside - v.overruns - v.inconclusive;
        v.soft_limit = limit.map(|l| match l {
            SoftLimit::Count(n) => n,
            SoftLimit::Fraction(f) => (f * ran_body as f64).floor() as u32,
        });
        let too_many = v.soft_limit.is_some_and(|l| v.soft_failures > l);
        let soft = failure.is_none() && too_many;
        let denom = match limit {
            Some(SoftLimit::Fraction(_)) => ran_body,
            _ => v.cases,
        };
        if soft {
            let (_, choices, orig_msg) = worst.take().expect("a miss was recorded");
            let ran = run_case(&mut body, Source::replay(&choices), cfg, true);
            if let Some(m) = ran.failure(true) {
                failure = Some((ran.choices, m));
            } else {
                v.status = Status::Violated;
                v.counterexample = Some(Counterexample {
                    message: format!(
                        "{} of {} cases missed, more than the {} allowed; the largest miss did not reproduce on replay (originally: {orig_msg})",
                        v.soft_failures,
                        denom,
                        v.soft_limit.unwrap_or(0)
                    ),
                    inputs: ran.notes,
                    choices: format_choices(&choices),
                    shrinks: 0,
                    from_corpus: false,
                });
                return v;
            }
        }

        if let Some((choices, message)) = failure {
            let (choices, message, shrinks) = shrink(choices, message, cfg.shrink_budget, |cand| {
                let ran = run_case(&mut body, Source::replay(cand), cfg, false);
                ran.failure(soft).map(|m| (ran.choices, m))
            });
            let message = if soft {
                format!(
                    "{} of {} cases missed, more than the {} allowed; the largest miss: {message}",
                    v.soft_failures,
                    denom,
                    v.soft_limit.unwrap_or(0)
                )
            } else {
                message
            };
            // One last replay to collect the shrunk case's inputs.
            let ran = run_case(&mut body, Source::replay(&choices), cfg, true);
            v.status = Status::Violated;
            v.counterexample = Some(Counterexample {
                message,
                inputs: ran.notes,
                choices: format_choices(&choices),
                shrinks,
                from_corpus,
            });
            return v;
        }
    }

    let skipped = v.rejected + v.outside + v.overruns + v.inconclusive;
    if v.cases == 0 || skipped * 2 > v.cases {
        v.status = Status::Vacuous;
        v.reason = Some(format!(
            "{skipped} of {} cases didn't run the body ({} rejected by `where`, {} outside the contract, {} too large, {} inconclusive)",
            v.cases, v.rejected, v.outside, v.overruns, v.inconclusive
        ));
    } else if no_spread > 0 && spread == 0 {
        v.status = Status::Vacuous;
        v.reason = Some(format!(
            "the seeds never gave different estimates, in {no_spread} cases where they should have: does the subject use its seed?"
        ));
    } else if v.actions_err > 0 && v.actions_ok == 0 {
        v.status = Status::Vacuous;
        v.reason = Some(format!(
            "all {} actions whose result isn't used returned Err, so the law never saw one succeed",
            v.actions_err
        ));
    }
    // Whatever the verdict, say why cases were inconclusive.
    if let Some(w) = &why {
        v.reason = Some(match v.reason.take() {
            Some(r) => format!("{r}; {w}"),
            None => format!("{} of {} cases were inconclusive: {w}", v.inconclusive, v.cases),
        });
    }
    v
}
