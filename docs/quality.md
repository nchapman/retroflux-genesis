# Checking retroflux-genesis

The SDK adapter in [src/lib.rs](../src/lib.rs) owns callbacks, startup
options and the state envelope. It dispatches to [SMS/GG](../src/sms.rs)
or [Genesis](../src/genesis.rs). Each machine schedules its own CPUs and
devices, and [cartridge.rs](../src/cartridge.rs) maps the guest address.
The moving bar in `src/machine.rs` exercises the no-content path separately.

## Public checks

Start with `mise run check`. The two lint reviews, `mise run lint:strict`
and `mise run lint:complexity`, are advisory. Inspect panic paths and large
functions in context. Explain surprising timing constants with a regression
test. For a fast path, compare against simple execution both inside its safe
window and at the first event that must stop it.

- `mise run coverage` reports native library and integration tests with
  default features. CI installs `cargo-llvm-cov` 0.9.1 and
  `mise exec -- rustup component add llvm-tools-preview`. Inline tests
  contribute to the total. Look for missed branches in image validation,
  restore and device scheduling, not a target percentage.
- `mise run audit` needs `cargo-deny` (tested with 0.22.3) and current
  RustSec data. It checks advisories, licenses, duplicate versions and
  sources, including development dependencies. Inspect warnings and review
  [the policy](../deny.toml) on lockfile changes. The license check excludes
  unpublished packages, including this workspace and the pinned SDK. Review
  those manually and resolve distribution rights separately.

## Comparing throughput

From the root of a trusted Git checkout with a committed lockfile:

```sh
mise run bench:native
mise run bench:compare -- HEAD --pairs 4 --json
```

This executes both revisions. Use Python 3, Git and tar on an idle machine.
The [driver](../tools/bench_compare.py) builds the same current
[probe](../examples/bench.rs) against the selected commit and worktree
in separate release directories. It alternates order and reports the median
paired change (negative is faster). Each process warms up for 30 steps and
times 600 more with counting sinks for each of the bar, SMS, GG and Genesis.
A fresh, untimed pass digests AV configuration, frames, audio, final machine
state and persistent memory.
Case order, step counts and digests must agree across trials. Check p95,
p99 and the slowest 60-step window as well as throughput. Profile a slow
window before optimizing; compare the optimized path with a simple stepper
at boundary cases. A matching digest is not a hardware correctness test.

## Profiling without release overhead

The [synthetic profile example](../examples/profile.rs) uses separate
release builds to time steps and count work. Generate a capture with no ROM:

```sh
mise run lock
umask 077
mkdir -p target
cargo run --release --locked --example profile > target/timing.json
cargo run --release --locked --example profile --features profile -- target/timing.json > target/capture.json
```

Render the capture with the pinned Lab:

```sh
mise run lab -- profile report --input target/capture.json --output target/report.json --html target/profile.html
```

Open the HTML locally. This single synthetic trial demonstrates the format,
not a performance claim. The [native profiling guide](https://github.com/nchapman/retroflux/blob/035e22445964b0643255b467cb9c48778d8dc908/docs/profiling.md)
explains how to query `capture.json` offline. `profile opportunities` ranks
shared leads by game and by time exposed, not predicted savings. `profile
contrast` finds windows with similar work counts but different timings.
This port's example only counts bar direction, not cartridge work.

For cartridge profiling, keep a small set of counters at
actual CPU, video, audio and scheduling events. Count zeroes and drain once
per host step; keep the hooks and storage behind `#[cfg(feature = "profile")]`.
Normal exports must not enable `profile`. Use frozen routes for performance
comparisons, keep captures private, and treat work counts as leads, not time.

## Extending the fixture

- The [adapter](../src/lib.rs) decodes and validates the one-byte column
  before committing it. Pin exact bytes, reject invalid values, and replay
  after a checkpoint as in [the headless tests](../tests/headless.rs).
  Keep host-owned battery data out of snapshots.
- `mise run test` also enables `diagnostics`. The display watch records
  one real store per step. For a CPU, observe at the bus, resolve physical
  aliases at access time, and leave unknown instruction PCs absent. Keep
  `retroflux-trace` optional; never ship a diagnostic build as the export.

## Timing a frozen recording

Use the private workspace described in [gameplay verification](../suites/gameplay/README.md).
The native benchmark uses the pinned SDK's bounded workload reader and
Lab's single-member ZIP resolver. Pipe the workload directly: it contains
private paths. The second command times the release export.

```sh
mise run lab -- --local retroflux.local.toml suite workload --suite genesis --case sonic-md --json \
  | mise exec -- cargo run --release --locked --example bench -- --workload
mise run bench:suite -- --suite genesis --case sonic-md
```

Timing and digest stability are not substitutes for `mise run verify`.
