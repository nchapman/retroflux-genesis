# One Sega core, two machine families

**This is a source-informed port of Genesis Plus GX, not a clean-room rewrite.**
Read the pinned source alongside implementation. Use the reference binary to
verify the Rust machine. See [port policy](AGENTS.md).

Build one deterministic Rust core and one libretro export for SG-1000, Master
System, Game Gear, Genesis and Sega CD. **Share devices where the hardware agrees, not an
entire motherboard because two systems contain a Z80.** The [roadmap](ROADMAP.md)
defines acceptance; the [suite guide](suites/gameplay/README.md) owns replay
commands. This document defines the design constraints, not a build order.

## Where the boundaries belong

```text
native SDK ─┬─ core: load, options, input and output translation
libretro ───┘    └─ selected machine (one active instance)
                    ├─ SG / SMS / GG: Z80 + 8-bit bus + Mode 4 or TMS + PSG
                    ├─ Genesis: 68000 + Z80 + two buses + Mode 5 + FM + PSG
                    ├─ Pico: Genesis without the Z80 or pads, plus a tablet
                    └─ Sega CD: Genesis plus a second 68000 with its own bus,
                       drawing, PCM, CD decoder and drive
```

Follow the Game Boy split (`src/machine.rs`, `src/sdk.rs`): the machine can
run without callbacks, a filesystem or a frontend. Neither adapter schedules
hardware, invents blank frames or owns a second copy of save RAM. Resolve a
validated profile at load, dispatch at the outer boundary and use concrete
devices inside each machine. No global current system, per-access profile
switch across all three machines or generic plugin bus is needed.

The host supplies a path. A disc stays open and is read during play. An explicit startup option selects the system first,
then the file extension, then a validated header. Library callers may pass
bytes without a name. Bind
region, clock divisors, pad wiring, memory layout and cartridge board to that
instance. Keep immutable image bytes separate from mutable bank registers
and save storage. As in NES `src/board`, the board translates addresses and
owns mapping side effects; CPU code must not know a game's identity. Keep
stable physical RAM views even when a window is remapped.

### Share the mechanism; put wiring in the machine

| Reuse | Keep local |
| --- | --- |
| Z80 registers, decoding and timed bus operations | SMS I/O, Pause NMI and mapper versus Genesis bank window, sound-bus ownership and reset |
| SMS/GG VDP timing and Mode 4 pipeline | GG paired palette writes, LCD viewport, Start port and stereo routing; crop output, not the simulated raster |
| PSG counters, noise and volume logic where equivalent | Chip variant, clocks, stereo gates, mixing and filter history; Genesis also needs YM2612 |
| Input snapshots and digital line primitives | SMS console edge, GG buttons and Genesis timed TH transitions, six-button phase and timeout |

Treat Mode 5 as its own device. Extract common raster or sprite primitives
only when tests show identical semantics. A shared renderer controlled by
system flags makes apparently local changes invalidate all three machines.

## Time is observable at the bus

Each machine owns one integer timeline, not one loop per frame per CPU.
Translate device clocks using exact divisors or retained remainders. Give
each recurring event one authoritative next deadline. As in GBA
`src/timeline.rs`, advance from the scheduled time, not the time an instruction
finally returned. Specify tie order for observable edges in tests. Never
borrow another core's frequencies, priorities or instruction granularity.

Use the NES timestamped-access and SNES bus-deadline patterns. A CPU issues a
timed operation; the machine advances affected devices to the access phase,
arbitrates ownership and stalls, commits side effects once, then exposes the
result and interrupt lines. Devices do not recursively run the other CPU.
The Genesis sound CPU must not advance past an unresolved bus grant; a stalled
68000 does not freeze the raster or sound. Test a grant concurrent with a Z80
access, a FIFO write during DMA and a status read straddling an IRQ edge.
A fast path may batch until the next observable edge, never across one.

A display write finishes affected pixels under the **old** state before
changing future pixels. Advance sound to each chip write before mutating it.
Presentation drains the samples actually due and reports raster geometry,
mode changes and repeat frames; it does not round a samples-per-frame constant
or reset an oscillator. Keep host input sampling distinct from guest reads:
multiple TH reads must not consume multiple recording steps.

## State is part of the architecture

Design state beside each device. A checkpoint must determine the next bus
transaction, pixel and sample, not just restore CPU registers. Include pending
arbitration, DMA and FIFO contents, partial VDP commands, palette latches,
interrupt lines, pad phase, clocks, mixer history and any retained presentation
data needed for a repeated frame. Distinguish first load, soft reset and
unload. None silently replaces live cartridge bytes.

Use a versioned layout bound to content and effective profile. Follow GB
`docs/save-states.md` and SNES `src/state`: decode separately, validate
cross-device constraints, rebuild derived caches, then commit atomically.
Reject invalid lengths, impossible phases and incompatible images without
changing the live machine or invalidating exposed RAM views. A normal state
load preserves host-owned saves; a branch restores the captured save context
as well. A warm tile cache and a cold reconstruction must be indistinguishable.

## Keep correctness cheap to investigate

Provide opt-in traces at transaction boundaries: time, bus owner, PC, logical
address, resolved physical bank, access width, value, stalls and IRQ edges.
Distinguish attempted writes from committed storage changes. Debug inspection
must not acknowledge interrupts or consume ports. Use existing Retroflux
trace, state and profiling services where applicable. Keep ordinary release
execution allocation-free in steady-state hot loops; no formatting per access.

Retain a simple stepping path for differential tests, not a second emulator.
As in GBA's batched-versus-deadline tests, vary run chunk sizes around events,
compare observable output **and** continuation state, then repeat from the same
checkpoint with different inputs. Profile real workloads before specializing;
rerun shared-device tests across both families. The cost of an optimization
includes keeping its equivalence test.
