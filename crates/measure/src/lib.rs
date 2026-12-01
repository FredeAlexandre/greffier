//! Measures for Greffier's tests and benchmarks, never linked into the app.
//!
//! - **Heap**: [`Counting`], a global allocator that counts the live bytes, their peak and the
//!   allocations; [`heap`] measures what a closure uses. Install it in a test or bench binary:
//!
//!   ```text
//!   #[global_allocator]
//!   static ALLOCATOR: greffier_measure::Counting = greffier_measure::Counting;
//!   ```
//!
//!   The counters are the whole process's: measure one thing at a time (one `#[test]` per file, or
//!   a `harness = false` bench).
//! - **Scenarios**: [`Bench`] runs named scenarios (duration and heap peak of each), prints a table
//!   and writes their results as Bencher Metric Format (BMF, version 1) JSON for `cargo xtask
//!   bench`.
//!
//! See docs/agents/benchmarks.md.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::{Duration, Instant};

static CURRENT: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static ALLOCATIONS: AtomicU64 = AtomicU64::new(0);

/// The system allocator, counting the live bytes, their peak and the allocations.
pub struct Counting;

fn grew(bytes: usize) {
    let now = CURRENT.fetch_add(bytes, Relaxed) + bytes;
    PEAK.fetch_max(now, Relaxed);
}

// SAFETY: every call is forwarded to the system allocator with the same arguments; the counters
// are only atomics on the side.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            ALLOCATIONS.fetch_add(1, Relaxed);
            grew(layout.size());
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            ALLOCATIONS.fetch_add(1, Relaxed);
            grew(layout.size());
        }
        p
    }

    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) };
        CURRENT.fetch_sub(layout.size(), Relaxed);
    }

    unsafe fn realloc(&self, p: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let q = unsafe { System.realloc(p, layout, size) };
        if !q.is_null() {
            ALLOCATIONS.fetch_add(1, Relaxed);
            if size >= layout.size() {
                grew(size - layout.size());
            } else {
                CURRENT.fetch_sub(layout.size() - size, Relaxed);
            }
        }
        q
    }
}

/// What a piece of code did on the heap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heap {
    /// The highest number of bytes it held at once, on top of what was live before it.
    pub peak_bytes: usize,
    /// Its allocations (a `realloc` counts as one).
    pub allocations: u64,
}

/// Runs `f` and measures its heap. Panics if [`Counting`] is not the global allocator.
pub fn heap<R>(f: impl FnOnce() -> R) -> (R, Heap) {
    let before = ALLOCATIONS.load(Relaxed);
    drop(std::hint::black_box(Box::new(0u8)));
    assert!(
        ALLOCATIONS.load(Relaxed) > before,
        "greffier_measure::Counting is not the global allocator of this binary: add\n    #[global_allocator]\n    static ALLOCATOR: greffier_measure::Counting = greffier_measure::Counting;"
    );
    let base = CURRENT.load(Relaxed);
    PEAK.store(base, Relaxed);
    let allocations = ALLOCATIONS.load(Relaxed);
    let result = f();
    let heap = Heap { peak_bytes: PEAK.load(Relaxed).saturating_sub(base), allocations: ALLOCATIONS.load(Relaxed) - allocations };
    (result, heap)
}

/// One scenario's results.
#[derive(Clone, Debug)]
pub struct Measure {
    pub name: String,
    /// What varies between runs of the same scenario (a size, a model): BMF parameters.
    pub parameters: Vec<(String, f64)>,
    /// The fastest, mean and slowest of the runs.
    pub durations: (Duration, Duration, Duration),
    /// The largest of the runs.
    pub heap: Heap,
}

/// Runs named scenarios from a `harness = false` bench: `cargo bench` (or `cargo xtask bench`).
///
/// Environment (set by `cargo xtask bench`): `GREFFIER_BENCH_ONLY` runs only the scenarios whose
/// name contains it; `GREFFIER_BENCH_OUT` is a folder where [`Bench::finish`] writes
/// `<group>.json`.
pub struct Bench {
    group: String,
    only: Option<String>,
    measures: Vec<Measure>,
}

impl Bench {
    /// `group` names the output file (usually the bench target's name).
    pub fn new(group: &str) -> Bench {
        Bench { group: group.to_string(), only: std::env::var("GREFFIER_BENCH_ONLY").ok().filter(|s| !s.is_empty()), measures: Vec::new() }
    }

    /// Runs `f` once to warm up, then `runs` times, each measured (duration and heap). Its result
    /// is kept from the optimizer.
    ///
    /// `parameters` are what varies between runs of the same scenario, like its input's size
    /// (`&[("minutes", 10.0)]`): Bencher keeps one history per scenario and parameters, and can
    /// compare them. A scenario with the same name and parameters twice panics.
    pub fn scenario<R>(&mut self, name: &str, parameters: &[(&str, f64)], runs: u32, mut f: impl FnMut() -> R) {
        let label = parameters.iter().fold(name.to_string(), |label, (k, v)| format!("{label} {k}={v}"));
        if self.only.as_ref().is_some_and(|only| !label.contains(only.as_str())) {
            return;
        }
        let parameters: Vec<(String, f64)> = parameters.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        assert!(!self.measures.iter().any(|m| m.name == name && m.parameters == parameters), "{label}: measured twice");
        assert!(runs > 0, "{label}: at least one run");
        std::hint::black_box(f());
        let mut durations = Vec::with_capacity(runs as usize);
        let mut largest = Heap { peak_bytes: 0, allocations: 0 };
        for _ in 0..runs {
            let start = Instant::now();
            let (result, heap) = heap(&mut f);
            durations.push(start.elapsed());
            drop(std::hint::black_box(result));
            largest = Heap { peak_bytes: largest.peak_bytes.max(heap.peak_bytes), allocations: largest.allocations.max(heap.allocations) };
        }
        let mean = durations.iter().sum::<Duration>() / runs;
        let (min, max) = (*durations.iter().min().unwrap(), *durations.iter().max().unwrap());
        eprintln!("{label:<44} {:>10.1} ms  (min {:.1}, max {:.1})  peak heap {:>8.1} MB  {} allocations", ms(mean), ms(min), ms(max), mb(largest.peak_bytes), largest.allocations);
        self.measures.push(Measure { name: name.to_string(), parameters, durations: (min, mean, max), heap: largest });
    }

    /// The measures as Bencher Metric Format, version 1: one entry per scenario and parameters,
    /// with `latency` in nanoseconds (`value` the mean, `lower_value` and `upper_value` the fastest
    /// and slowest runs), `peak-heap` in bytes and `allocations`.
    pub fn bmf(&self) -> serde_json::Value {
        let mut out = serde_json::Map::new();
        for m in &self.measures {
            let (min, mean, max) = m.durations;
            let mut entry = serde_json::json!({ "measures": {
                "latency": { "value": mean.as_nanos() as f64, "lower_value": min.as_nanos() as f64, "upper_value": max.as_nanos() as f64 },
                "peak-heap": { "value": m.heap.peak_bytes as f64 },
                "allocations": { "value": m.heap.allocations as f64 },
            } });
            if !m.parameters.is_empty() {
                entry["parameters"] = m.parameters.iter().map(|(k, v)| (k.clone(), number(*v))).collect::<serde_json::Map<_, _>>().into();
            }
            match out.entry(m.name.clone()).or_insert_with(|| serde_json::json!([])) {
                serde_json::Value::Array(entries) => entries.push(entry),
                _ => unreachable!("every scenario is an array"),
            }
        }
        serde_json::Value::Object(out)
    }

    /// Writes the measures to `$GREFFIER_BENCH_OUT/<group>.json` when it is set.
    pub fn finish(self) {
        let Some(folder) = std::env::var_os("GREFFIER_BENCH_OUT").map(PathBuf::from) else { return };
        let file = folder.join(format!("{}.json", self.group));
        let json = serde_json::to_string_pretty(&self.bmf()).expect("BMF");
        if let Err(e) = std::fs::create_dir_all(&folder).and_then(|()| std::fs::write(&file, json)) {
            panic!("{}: {e}", file.display());
        }
    }
}

/// A whole number stays one in the JSON (`10`, not `10.0`), as the parameters read in Bencher.
fn number(v: f64) -> serde_json::Value {
    if v.fract() == 0.0 && v.abs() < 1e15 { serde_json::json!(v as i64) } else { serde_json::json!(v) }
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

fn mb(bytes: usize) -> f64 {
    bytes as f64 / 1e6
}
