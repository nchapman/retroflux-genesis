# Checking retroflux-genesis

The SDK adapter in [src/lib.rs](../src/lib.rs) owns callbacks, startup
options and the state envelope. It dispatches to [SMS/GG](../src/sms.rs)
or [Genesis](../src/genesis.rs). Each machine schedules its own CPUs and
devices, and [cartridge.rs](../src/cartridge.rs) maps the guest address.
The moving bar in `src/machine.rs` exercises the no-content path separately.

## Audio qualification

- **Hardware fidelity.** Check stereo PSG impulse timing and FM mixing against the reference in `src/sound.rs`. A post-mix low-pass changes timbre; it does not establish the response of a particular console revision. Independent hardware captures are still needed.
- **Signal integrity.** Restore pending pan, noise and filter history in `src/sound.rs`. Check clipping feedback in `src/sound/blip.rs`. Compare filtered and compatibility results separately and measure SMS and Game Gear independently.
- **Playback quality.** Capture the 44,100 Hz guest output before host conversion. Check queue depth, underruns, drops and latency separately on desktop and handheld. Level-matched listening during pause, resume and rate changes is still needed.

For an output-preserving change require identical sample counts, PCM digests
and restored output, and no new steady-state allocations. The historical
[paired calibration](https://github.com/nchapman/retroflux/blob/c3f47c0b7dec7b9ec516ce0c4f8c6b4bda75ba4e/docs/dsp.md#post-review-calibration)
measured 346,271 ns p95 per synthetic frame on `genesis`.
Use that result as a reference, not a portable time limit. Recalibrate with
identical builds on the test host, then alternate base and candidate.
Investigate repeatable slowdowns outside the same-build noise on each
workload. Record intentional sound changes against a separate audio baseline.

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

- `mise run fuzz:8bit` compares random 8-bit programs with the trusted
  reference core in `retroflux.local.toml`. It needs no ROMs. With the default
  seed, 399 of 400 match. About one in 200 differs with other seeds, after a
  status read or a video write within a few cycles of a line's start.
  Investigate any more than that.
- `mise run fuzz:boards` does the same with random programs on every special
  Genesis cartridge board. All of them match.
- `mise run fuzz:lock-on` does the same with made-up ROMs for each lock-on
  device. All of them match.
- `mise run fuzz:mode-1` does the same with cartridges that use a Sega CD, with
  random data as its BIOS and an empty drive. All of them match. The program
  lists what it leaves out because the reference core gets it wrong.
- `mise run fuzz:controllers` does the same with random reads and writes to the
  controller ports, for random pairs of controllers. It skips a few cases where
  the reference core confuses two controllers. Recordings cannot hold mouse,
  pointer or gun movement, so those stay still. Differences on the 8-bit
  consoles have the same rate and causes as `fuzz:8bit`.

## Test the export without a ROM

After `mise run build:export`, try the library with the Retroflux frontend on
PATH, then use Lab to check conformance and generate RetroArch metadata.
Use `.so` instead of `.dylib` on Linux. Load only trusted cores: these
commands execute native code in-process. They do not qualify a release or
prove RetroArch support.

```sh
core=target/release/libretroflux_genesis_libretro.dylib
retroflux run --core "$core" --headless --frames 60
mise run lab -- conformance --core "$core"
mise run lab -- core-info --core "$core" --metadata libretro/core-info.toml --output-dir target
```

The first Lab run builds the pinned revision with Cargo and caches it across
projects. No global install or sibling checkout is needed. For a trusted
development build, set `RETROFLUX_LAB` to its executable path.

## Native loads

Use `Load::path(&absolute_path).options(&choices).firmware(&files)` for a
cartridge or disc, or `Content::None` for the diagnostic bar. For a save key,
`NativeSession::load_with_metadata(load, Core::save_identity)` returns the
session and its snapshot content key. For Sega CD the key uses the BIOS,
first disc header and track layout, not a hash of every sector. It stays
fixed when the player switches discs. Do not use it as a recording ID.

## Native diagnostics

Enable `--features diagnostics` and pass a mutable reference to a
`retroflux_trace::watch::Watch` or a trace created with
`native_retroflux_genesis::diagnostics::Trace::new(limit)?` to
`NativeSession::step_observed`. Watch `system` at a physical byte offset in
`system_ram()` (`display` byte zero for the no-content fixture). Traces retain
the first `limit` events across observed steps; check `dropped()` before drawing
conclusions. See [the synthetic guests](../tests/diagnostics.rs) for examples.

## Comparing throughput

From the root of a trusted Git checkout with a committed lockfile:

```sh
mise run bench:native
mise run bench:compare -- HEAD --pairs 4 --json
```

This executes both revisions. Use Python 3, Git and tar on an idle machine.
The pinned Lab `bench-compare` command builds the same current
[probe](../examples/bench.rs), [workload helper](../examples/profile/workload.rs)
and [image helper](../examples/profile/image.rs) against the selected commit
and worktree in separate release directories. Both the benchmark and profiler
need a base with `retroflux-archive` as a direct dev-dependency. Older manifests
that only included the decoder through `retroflux-libretro` cannot build the
current examples.

Lab alternates order and reports the median paired change (negative is faster). Each process warms up for 30 steps and
times 600 more with counting sinks for each probe: the bar, SMS, GG, Genesis,
Z80 prefixes and 68000 effective addresses.
A fresh, untimed pass digests AV configuration, frames, audio, final machine
state and persistent memory. The synthetic Genesis and 68000 probes explicitly
use `retroflux_genesis_audio_filter=disabled` to preserve their original digests.
The benchmark and profiler apply the cartridge modes in [retroflux.toml](../retroflux.toml):
US region for all three, FM disabled on SMS and the audio filter disabled
on Genesis. Older exports can still select defaults with an empty list or
just disable the Genesis filter. Other overrides are rejected. Timing and
verification use the same settings. Compare against revisions supporting
the requested options.

Case order, step counts and digests must agree across trials. Check p95,
p99 and the slowest 60-step window as well as throughput. Profile a slow
window before optimizing; compare the optimized path with a simple stepper
at boundary cases. A matching digest is not a hardware correctness test.

## Profiling without release overhead

Use a trusted checkout with the private paths configured for Lab. The
Lab `profile capture` command obtains verified frozen inputs from
`suite workload` (default: `genesis`). The [task](../mise.toml) also supplies the
[drilldowns](../examples/profile/drilldowns.json) for bus activity and video rows.
Choose a new private directory for each run. Do not commit captures, HTML,
or raw samples.

```sh
mise run profile -- --suite genesis --output target/profiles/md
mise run profile -- --suite sms --output target/profiles/sms
mise run profile -- --suite gg --output target/profiles/gg
mise run profile -- --suite genesis --case sonic-md --first 1400 --frames 240 --sample --output target/profiles/window
mise run profile:compare -- --base HEAD --suite genesis --case sonic-md --first 1400 --frames 240
```

Open `index.html` locally. Timing is a release SDK step with counting sinks;
load, one-based pre-roll, input decoding and a fresh **whole-route** digest
are outside it. Three trials by default. A separate `profile` build replays
the same frames and counts guest events. Each pass must agree on identity,
order, frame range and digest. `--timing-only` omits counters. Sampling uses
another optimized build with symbols and macOS `sample` or Linux `perf`.
Only stacks rooted at `profile_window` count. Increase `--repeat` for short
intervals. Zooming a chart does not narrow the sampled stacks.

For comparisons, specify a **trusted** commit compatible with the current
example and its SDK imports. Both revisions execute with their own lockfiles.
Eight pairs by default, alternating order. Only candidate work is instrumented.
Use an idle machine, check individual verdicts (negative is faster), rerun
suspect windows and require frozen parity before accepting improvements.

### Investigate a capture offline

```sh
map=target/profiles/md/capture.json
mise run lab -- profile opportunities --input "$map"
mise run lab -- profile breakdown --input "$map" --counter video.tile_rows
mise run lab -- profile contrast --input "$map" --counter video.tile_rows --counter m68k.dispatch --frames 240 --tolerance-pct 5
mise run lab -- profile explain --input "$map" --case genesis/sonic-md --first 1400 --frames 240 --counter video.tile_rows
```

Contrast matches windows by mean work, not scene. Explain both intervals
it suggests, then sample each with its own `--case` (omit the suite prefix).
Exposure is the time of whole routes exhibiting a signal, **not** expected
savings. See the [profiling guide](https://github.com/nchapman/retroflux/blob/b6e28c7e5c8a34e2c0f70a4aa0071c7bad9da032/docs/profiling.md)
for confidence intervals, missing data and limits on combined inputs.

### Counter semantics

- CPU dispatch counts fetched instructions, not cycles. Z80 prefix chains
  count once. Halt/idle steps and interrupt entries are separate. Genesis
  `dist.bus.access` counts 68000 bus calls by width and direction, including
  prefetch, not committed bytes. `m68k.wait_ticks` sums post-step VDP stalls
  and pending bus waits in master clocks, not refresh or sound CPU waits.
- `dist.video.rows` partitions scanline compositions by active/blank display,
  including redraws. Sprite rows are entries visited by the object renderer;
  Genesis tile rows are eight-pixel pattern reads across planes and sprites,
  including the clipped parts of boundary columns. `video.row_reuse` counts
  reads of the same physical row since its last change within this step,
  independent of palette and orientation. `video.vram_changes` counts changed
  VRAM words (including non-pattern data), not write attempts.
  Mapped pixels count RGB conversions, including remaps but excluding the GG
  crop exterior. VDP advance calls include no-ops. Data/control writes count
  port calls. External DMA counts supplied words; internal DMA counts transfer
  iterations, not bytes.
- PSG writes exclude stereo routing. Transitions count explicit channel clock iterations, excluding silent tone
  half-periods skipped in bulk.
  FM writes count port writes, batches count advances producing samples,
  and samples count native chip output before host resampling.
- Absent devices are omitted, not measured zeros. No counters in default
  builds. The ROM-free [bar example](../examples/profile_bar.rs) remains
  available with `cargo run --release --locked --example profile_bar` and
  its separate `--features profile -- TIMING_JSON` pass.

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
checks the exact exported archive member name and content identity.
Pipe the workload directly: it contains private paths. The second command
times the release export.

```sh
mise run lab -- --local retroflux.local.toml suite workload --suite genesis --case sonic-md --json \
  | mise exec -- cargo run --release --locked --example bench -- --workload
mise run bench:suite -- --suite genesis --case sonic-md
```

Timing and digest stability are not substitutes for `mise run verify`.
