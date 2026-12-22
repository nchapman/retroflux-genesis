# retroflux-genesis

[Download v0.2.0](https://github.com/nchapman/retroflux-genesis/releases/tag/v0.2.0) · Technical preview (non-commercial use only)

A Rust port of [Genesis Plus GX](NOTICE-Genesis-Plus-GX.md) for NTSC-U
Master System, Game Gear and Genesis (Mega Drive) cartridges. No BIOS is
needed. Genesis FM is enabled; Master System FM, PAL, specialty boards and
Sega CD are outside the [acceptance scope](ROADMAP.md).

[The 8-bit machines](src/sms.rs) and [Genesis](src/genesis.rs) share one
[Retroflux SDK](https://github.com/nchapman/retroflux/blob/5f0edbb64e400f819bf04ff0456f3364cce81fd8/CORE_SDK.md)
adapter in `src/lib.rs`. [The libretro export](libretro/) uses the same
machines. With no content, the core runs a moving bar and stereo tone for
ROM-free checks.

Load a `.sms`, `.gg`, `.md`, `.gen` or `.bin` image. If the header is ambiguous,
set `retroflux_genesis_system` to `sms`, `gg` or `genesis` before loading.
`retroflux_genesis_pad` selects `auto` (cartridge header), `3-button` or
`6-button` at startup. On Genesis, switch either port at runtime to MD Joypad
3 Button (257) or 6 Button (513). RetroPad (1) returns that port to the
startup choice. Soft reset keeps the selection. Snapshots require the same
cartridge and effective pad types in the same ports. Reselect them before
restoring; a rejected restore leaves the core playable.

Genesis / Mega Drive play defaults to `retroflux_genesis_audio_filter=low-pass`
in both native and libretro frontends. This gives the final stereo mix Model 1
voicing at the Genesis Plus GX default strength (60%) without changing sample
timing. Master System, Game Gear and the no-content fixture ignore the option.

**For existing unfiltered save states**, select `disabled` before loading the
cartridge. Restore with the same setting used to save: filtered states include
the last stereo pair, while `disabled` retains the original state format.
Frozen Genesis comparisons explicitly use `disabled` to match the reference.

Save RAM belongs to the host. Restore both state and save RAM for a full
replay. Parallel SRAM is supported; serial EEPROM is not. See the
[ROM-free evidence and limits](VERIFICATION.md#rom-free-follow-up-sdk-5f0edbb).

Install mise and a C compiler/linker (on Linux also install `pkg-config`,
`libasound2-dev` and `libudev-dev`). Review `mise.toml`, then run:

```sh
mise trust
mise install
mise tasks
mise run check
mise run build:export
```

Run `mise run lab -- suite list` to see gameplay suites. The first Lab run
builds the pinned release with Cargo and caches it across projects. No global
install or sibling checkout is needed. For a trusted development build, set
`RETROFLUX_LAB` to its executable path.

For native transaction diagnostics, enable `--features diagnostics` and pass
`retroflux_trace::watch::Watch` or `native_retroflux_genesis::diagnostics::Trace::new(limit)?`
to `NativeSession::step_observed`. Watch `system` at a physical byte offset in
`system_ram()` (`display` byte zero for the no-content fixture). Traces retain
the first `limit` events across observed steps; check `dropped()` before drawing
conclusions. See [the synthetic guests](tests/diagnostics.rs) for examples.

See [quality checks](docs/quality.md) for coverage, dependency audits,
advisory lints and ROM-free benchmark comparisons.
`mise run build:export` builds the locked workspace in release mode. Try the
export with the Retroflux frontend on PATH (Linux: use `.so`):

```sh
retroflux run --core target/release/libretroflux_genesis_libretro.dylib --headless --frames 60
```

Exercise the built library and generate its RetroArch metadata with the
pinned Lab (Linux: use `.so`):

```sh
core=target/release/libretroflux_genesis_libretro.dylib
mise run lab -- conformance --core "$core"
mise run lab -- core-info --core "$core" --metadata libretro/core-info.toml --output-dir target
```

These commands execute native
code in-process and do not qualify a release or prove RetroArch support.

See [PLAN.md](PLAN.md) for the architecture. `mise run doctor:public` checks
public plans and pins without private files. Neither CI nor `check` proves parity.

For acceptance, copy `retroflux.local.example.toml` to `retroflux.local.toml`
and review every path before authorizing it. After `build:export`, run
`mise run doctor` to check local readiness without loading cores.
`mise run verify` rebuilds the candidate and runs all frozen acceptance suites.
Keep binaries, firmware, content, saves, recordings and credentials private.
Loading a core runs native code; use only trusted libraries.
See [gameplay verification](suites/gameplay/README.md) for project commands.

## CPU execution

The [Z80](src/z80.rs) runs as the main CPU on Master System and Game Gear
and the secondary CPU on Genesis. Both it and the [68000](src/m68k.rs)
use checked instruction maps. The machine owns timed bus operations and
interrupts.

The Z80 base map covers unprefixed, DD and FD instructions. The toolkit
specializes it at build time. CB, DDCB and FDCB share a smaller map;
indexed results may update both memory and a register. The ED map includes
block repeats, aliases and undefined two-fetch operations.

Run `mise run test:cpu` for release library tests, or `mise run verify` for
frozen replay. The [Z80 pilot comparison](docs/z80-toolkit.md) records
the earlier two-interpreter experiment, not the current build.

## License

The [upstream terms](LICENSE-Genesis-Plus-GX.txt) restrict commercial use
and redistribution. See [port provenance](NOTICE-Genesis-Plus-GX.md) for
file-specific notices. `NOTICE-Retroflux` covers the starter material separately.
