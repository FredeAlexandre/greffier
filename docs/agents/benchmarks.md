# Benchmarks

How fast and how heavy Greffier's code is, measured on the developer's machine. Nothing here is
built into the app users install: benchmarks and measures are `[[bench]]` targets and
dev-dependencies only.

## Run

```sh
cargo xtask bench                      # every scenario, release build; prints one line per scenario
cargo xtask bench --only resampling    # the scenarios whose name contains "resampling"
cargo xtask bench --upload             # and send the results to Bencher, filed under the current commit
```

Each run writes `target/bench/<run>/results.json` (Bencher Metric Format, version 1). Per scenario
and parameters:

| Measure | Unit | Meaning |
|---|---|---|
| `latency` | ns | `value`: mean of the runs; `lower_value`, `upper_value`: the fastest and slowest |
| `peak-heap` | bytes | the most heap the scenario held at once (largest run) |
| `allocations` | count | its allocations (largest run) |

## Upload to Bencher

The history lives in a self-hosted Bencher (project `greffier`). `--upload` needs:

- the `bencher` CLI on the PATH, at the server's version;
- `BENCHER_HOST` (the API URL) and `BENCHER_TESTBED` (this machine's name in Bencher), e.g. in the
  shell profile;
- an API key: `BENCHER_API_KEY`, or the login keychain item "Greffier Bencher"
  (`security add-generic-password -a "$USER" -s "Greffier Bencher" -w`);
- a clean working tree: results are filed under the current commit's hash. A branch other than
  `main` starts from `main`'s history and thresholds.

### Thresholds and alerts

A result raises an alert when it is worse than the last 30 of the same scenario and parameters,
on the same testbed. The thresholds are `THRESHOLDS` in `xtask/src/bench.rs`, set by every upload
from `main` (any other is removed): `latency` by a t-test (slower with 99 % confidence), `peak-heap`
and `allocations` past 10 % above their mean. An alert makes `--upload` fail; the results are saved
all the same, and the alert is in Bencher's console.

## Add a scenario

A scenario is a named closure in a `harness = false` bench target of the crate whose code it
measures:

1. `crates/<crate>/Cargo.toml`: `greffier-measure = { path = "../measure" }` in
   `[dev-dependencies]`, and
   ```toml
   [[bench]]
   name = "<group>"
   harness = false
   ```
2. `crates/<crate>/benches/<group>.rs`, like `crates/engines/benches/resampling.rs`:
   ```rust
   #[global_allocator]
   static ALLOCATOR: greffier_measure::Counting = greffier_measure::Counting;

   fn main() {
       let mut bench = greffier_measure::Bench::new("<group>");
       for minutes in [1, 10] {
           let input = /* prepared outside the measure */;
           bench.scenario("<group>/<what>", &[("minutes", minutes as f64)], 5, || work(&input));
       }
       bench.finish();
   }
   ```
   Name scenarios `<group>/<what>` (`resampling/48k-to-16k`) and put what varies (a size, a model)
   in the parameters (`&[]` when nothing does): Bencher keeps one history per scenario and
   parameters, and compares them. Both are the history's identity, so don't rename either lightly.
   `--only` matches the name and parameters as printed (`resampling/48k-to-16k minutes=10`).
3. A scenario needing local resources (models, reference audio, macOS permissions) checks them
   and skips itself with a line on stderr when one is missing, like the smoke tests.
4. A scenario needing instrumentation inside the app goes behind a Cargo feature (`bench`), never in
   the default build.

## Heap assertions in tests

`greffier_measure::heap(|| …)` returns what a closure held at its peak and its allocations. With
`Counting` as the test binary's global allocator, it turns a memory budget into a normal test
that runs in `cargo test` and CI (`crates/engines/tests/memory_resampling.rs`). The counters are
the whole process's: **one `#[test]` per file**.

Time is not asserted in tests: it depends on the machine and CI runners are noisy. Bencher's
history and thresholds watch it instead.
