use std::fmt::Write;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(crate) enum Stage {
    Config,
    Setup,
    Projects,
    Walk,
    Read,
    Parse,
    Dependencies,
    Declarations,
    SdkSwift,
    SdkObjc,
    SdkC,
    Norms,
    Output,
}

const NAMES: [&str; 13] = [
    "config",
    "norm setup",
    "projects",
    "walk",
    "read",
    "parse",
    "dependencies",
    "declarations",
    "sdk swift",
    "sdk objc",
    "sdk c",
    "norms",
    "output",
];

struct Span {
    first: AtomicU64,
    last: AtomicU64,
    threads: AtomicU64,
}

impl Span {
    const fn new() -> Self {
        Self { first: AtomicU64::new(u64::MAX), last: AtomicU64::new(0), threads: AtomicU64::new(0) }
    }
}

static STARTED: OnceLock<Instant> = OnceLock::new();
static SPANS: [Span; NAMES.len()] = [const { Span::new() }; NAMES.len()];

pub(crate) fn start() {
    let _ = STARTED.get_or_init(Instant::now);
}

pub(crate) fn begin() -> Option<Instant> {
    STARTED.get().map(|_| Instant::now())
}

pub(crate) fn end(stage: Stage, began: Option<Instant>) {
    record(stage, began, true, true);
}

pub(crate) fn wall(stage: Stage, began: Option<Instant>) {
    record(stage, began, true, false);
}

pub(crate) fn work(stage: Stage, began: Option<Instant>) {
    record(stage, began, false, true);
}

fn nanos(duration: Duration) -> u64 {
    u64::try_from(duration.as_nanos()).unwrap_or(u64::MAX)
}

fn record(stage: Stage, began: Option<Instant>, wall: bool, threads: bool) {
    let (Some(began), Some(&started)) = (began, STARTED.get()) else { return };
    let ended = Instant::now();
    let span = &SPANS[stage as usize];
    if wall {
        span.first.fetch_min(nanos(began.saturating_duration_since(started)), Ordering::Relaxed);
        span.last.fetch_max(nanos(ended.saturating_duration_since(started)), Ordering::Relaxed);
    }
    if threads {
        span.threads.fetch_add(nanos(ended.saturating_duration_since(began)), Ordering::Relaxed);
    }
}

fn milliseconds(nanos: u64) -> f64 {
    Duration::from_nanos(nanos).as_secs_f64() * 1000.0
}

pub(crate) fn table() -> String {
    let Some(started) = STARTED.get() else { return String::new() };
    let whole = started.elapsed().as_secs_f64() * 1000.0;
    let width = NAMES.iter().map(|name| name.len()).max().unwrap_or(0).max("whole run".len());
    let mut out = String::from(
        "regula: --timings: stages, wall clock from the start of the run and time summed over every thread\n",
    );
    let _ = writeln!(
        out,
        "{:<width$}  {:>9}  {:>9}  {:>9}  {:>12}",
        "STAGE", "FROM (ms)", "TO (ms)", "WALL (ms)", "THREADS (ms)"
    );
    for (name, span) in NAMES.iter().zip(&SPANS) {
        let first = span.first.load(Ordering::Relaxed);
        let last = span.last.load(Ordering::Relaxed);
        let threads = span.threads.load(Ordering::Relaxed);
        if first == u64::MAX {
            let _ = writeln!(out, "{name:<width$}  {:>9}  {:>9}  {:>9}  {:>12}", "-", "-", "-", "-");
            continue;
        }
        let (from, to) = (milliseconds(first), milliseconds(last));
        let _ = writeln!(
            out,
            "{name:<width$}  {from:>9.1}  {to:>9.1}  {:>9.1}  {:>12.1}",
            to - from,
            milliseconds(threads)
        );
    }
    let _ = writeln!(out, "{:<width$}  {:>9.1}  {whole:>9.1}  {whole:>9.1}  {:>12}", "whole run", 0.0, "-");
    out
}
