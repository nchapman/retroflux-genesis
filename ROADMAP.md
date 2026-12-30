# Acceptance contract

[Architecture](PLAN.md) · [Replay and collection guide](suites/gameplay/README.md)

**Port Genesis Plus GX into Rust. This is not a clean-room project.** Read the
[pinned upstream source](suites/gameplay/README.md) for device behavior,
timing and quirks. Follow [the port policy](AGENTS.md) for provenance and
licensing. Use existing frozen inputs to find the first divergence and probe
specific uncertainties. No game-specific output
patches or recorded-state shortcuts.

## Scope

| NTSC, no BIOS | Distinct games | First reviewed landmark |
| --- | ---: | --- |
| Master System | 25 | Alex Kidd descending at 900 |
| Game Gear | 25 | Sonic jumping at 780 |
| Genesis | 50 | Sonic on the bridge at 1,440 |

Those are the original 100 cases. Acceptance also requires the
[300 shared recordings](suites/gameplay/README.md#shared-acceptance):
100 Genesis, 60 SMS, 60 Game Gear, 40 SG-1000 and 40 US Sega CD with
pinned firmware. Some titles have multiple routes. Pico has neutral boots
only, not frozen gameplay. A successful launch is not gameplay parity.

The CD unit's two 68000s take turns more finely than the reference's once the
sub CPU has released the main one from polling. That moves some sub CPU writes
by under a scanline, as in *Time Gal*'s audio.

Standard cartridges and saves, stock timing, SMS FM off, **with** Genesis FM.
PAL timing works but has no frozen suite. Defer exotic boards and other peripherals. Count each title once
per system, not once per route or controller. Missing coverage is blocked.

## Evidence required, in any implementation order

- **Load and isolation.** Pilot preflight succeeded but the starter failed
  before frame 0 (`no matching ZIP member`). Advertise actual cartridge
  extensions including `sms`, `gg`, `md` in the SDK and export metadata.
  Prove identical extracted bytes and profile in native and exported runs.
  Switch systems on reload without leaking options, buffers or saves.
- **Exact output.** From cold power-on with empty storage compare `video,audio,av`
  through the last recorded step. No startup grace period. The three pilots
  each matched 1,920 frames independently on the reference. Enabling borders
  only on the comparison side differed at frame 0 in all three. Neither is
  candidate evidence. Use a simple tone and timed register writes to isolate
  first sample, phase, gain, filtering and stereo order before diagnosing a
  long audio mismatch. Preserve exact sample comparisons even if difficult.
- **Controls.** Prove SMS Pause NMI, GG Start and both Genesis pad protocols.
  Joypad Auto and a passing Sonic route do not prove six-button input. Verify
  the effective device on both sides, TH sequence, timeout and observable
  extra-button effects. If subclass selection cannot reach the SDK, report a
  host blocker. Do not count a button name alone as coverage.
- **Lifecycle.** Require native/export equivalence and cross-restore, repeated
  cold load, soft reset, unload/reload and independent instances. Branch at
  load and during play, including pending DMA and partial sound work. Compare
  every output and continuation state with an uninterrupted run. Test real
  save writes, cold persistence, state-only ownership, full-context restore
  and no-save boards separately. Skips are not passes.

Keep the no-content and synthetic cartridge regressions alongside gameplay
coverage. Run `mise run check`, public and private doctor, `mise run verify`
and the [lifecycle checks](suites/gameplay/README.md#verify). Report revisions,
build and lock digests and matched/differing/blocked counts per system. For
each failure include the last match, first differing frame, channel, values
and a single-case command. Reduce it to a device test; never change the pins.
