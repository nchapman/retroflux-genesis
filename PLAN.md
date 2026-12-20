# Cartridge port plan

Build one deterministic Rust machine with a native Retroflux SDK adapter and
**one libretro export** for all three systems. Match the observable behavior
of one pinned [ekeeke/Genesis-Plus-GX](https://github.com/ekeeke/Genesis-Plus-GX)
libretro build, including quirks. This is route parity, not a hardware claim.
See the [roadmap](ROADMAP.md) for gates and current status.

## Acceptance contract

| System | Distinct games | Input coverage |
| --- | ---: | --- |
| Master System (SMS) | 25 | Two-button pad, console Pause |
| Game Gear (GG) | 25 | Built-in controls and Start |
| Genesis / Mega Drive | 50 | Both three- and six-button pads |

Use NTSC timing, no optional BIOS, standard cartridge mappings and cartridge
saves. Start gameplay from cold power-on with empty storage. Test persistence
separately. Pin the exact region, effective core options, A/V settings, port
assignments and button mapping for each mode; exercise the extra buttons in a
six-button case. A second route or pad mode does not add a game. Defer exotic
mappers and the optional SMS FM expansion. Genesis FM is required. Sega CD,
other systems, PAL and additional peripherals are out of scope.

Treat the reference as a black box. Record revision, platform, build flags,
binary SHA-256, license and notices. Use public hardware and API documentation,
original probes and public-interface observations only. Do not inspect or
translate emulator source or reverse engineer binaries. Keep private assets,
recordings, credentials and local configuration out of Git, including raw
`.md` cartridges that look like Markdown.

## Machine boundaries

Select and validate a system profile at load; reject ambiguous or unsupported
content rather than silently choosing Genesis. Keep clocks, bus maps, video
geometry, input wiring and save layout in the machine, not the adapters.
Schedule devices on integer ticks with explicit event ordering. Preserve clock
remainders, pending interrupts and audio phase across frame boundaries.

- **SMS first:** implement Z80 execution, memory and I/O buses, bank switching,
  RAM and save mapping. Connect Mode 4 VDP ports, scanlines, sprites and IRQs,
  PSG audio, pad reads and Pause NMI.
- **GG next:** reuse the SMS bus and devices where behavior agrees. Test GG
  ports and Start, palette writes, the 160×144 viewport within the raster and
  stereo PSG routing independently.
- **Genesis last:** add the 68000 and its bus, Z80 sound bus arbitration,
  reset and banking, Mode 5 VDP with DMA and interrupts, YM2612 plus PSG
  mixing, cartridge saves and timed pad handshakes. Reuse Z80 and PSG logic,
  not SMS clocks, address maps or video assumptions.

## Verification loop

Follow [gameplay verification](suites/gameplay/README.md). Freeze one reviewed
pilot per system **before any batch or device work**. Use only the approved AI
player for new routes; stop if unavailable. Watch each replay, record a gameplay
event and frame, and reject menu-only attempts. Confirm offline reference
self-replay, independent reproduction without saves or a player, and detection
of a deliberate mismatch on a disposable fixture. Self-replay is not parity.

For each system, build a path from reset to the first frame, then the pilot
event and final frame. With trusted paths and pins configured, isolate a case:

```sh
mise run build:export
mise run doctor
mise run lab -- --local retroflux.local.toml suite run --suite NAME --case ID
```

1. Compare from power-on. Record the first differing frame and channel:
   geometry or pixel coordinate, audio count or sample, timing or input poll.
   Check configuration and the last matching frame before blaming a device.
2. Narrow the interval with candidate-only traces of ticks, PC, bus accesses,
   IRQs, scanline and audio writes. Use original diagnostic cartridges to
   isolate observable behavior. Diagnostics never count as gameplay.
3. Write a failing regression, fix the device, replay the case and rerun
   affected systems. Never patch a title, relax a comparison or move the pins.

For each profile compare native and exported runs on identical inputs. Test
repeatable cold boot, soft reset, unload/reload and cross-system isolation.
Restore a candidate state mid-route and require an identical A/V suffix;
reject corrupt or incompatible states without mutation. Verify save memory
size, writes and persistence across a fresh load, plus no-save cartridges.
Do not assume reference state files are portable.

During hardware implementation, test repeated branching at cold power-on
and mid-game. Try distinct inputs, restoring the same checkpoint after each
branch, including the full cartridge save context. Require the chosen continuation
to match an uninterrupted run exactly on every frame: video bytes, stereo
samples, AV mode and changes, and subsequent machine and storage state.
