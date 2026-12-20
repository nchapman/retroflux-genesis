# retroflux-genesis

A Rust port of [Genesis Plus GX](NOTICE-Genesis-Plus-GX.md) for NTSC-U
Master System, Game Gear and Genesis (Mega Drive) cartridges. No BIOS is
needed. Genesis FM is enabled; Master System FM, PAL, specialty boards and
Sega CD are outside the [acceptance scope](ROADMAP.md).

[The 8-bit machines](src/sms.rs) and [Genesis](src/genesis.rs) share one
[Retroflux SDK](https://github.com/nchapman/retroflux/blob/cfabb3361fd1290c7b9dca87a47558fff5119ec8/CORE_SDK.md),
adapter in `src/lib.rs`. [The libretro export](libretro/) uses the same
machines. With no content, the core runs a moving bar and stereo tone for
ROM-free checks.

Load a `.sms`, `.gg`, `.md`, `.gen` or `.bin` image. If the header is ambiguous,
set `retroflux_genesis_system` to `sms`, `gg` or `genesis` before loading.
`retroflux_genesis_pad` selects `auto` (cartridge header), `3-button` or
`6-button` at startup. Snapshots are bound to the cartridge and profile;
save RAM belongs to the host. Restore both for a full replay.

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

## Opt-in Z80 interpreter

Stock remains the default. The `cpu-toolkit` feature selects the
[checked Z80 decoder](src/z80/toolkit.rs) for the main CPU on Master System
and Game Gear and the secondary CPU on Genesis. It does not change the 68000.
Both builds use the same registers, state format, timed bus and interrupt and
prefix handling. The toolkit build never falls back to stock instruction
dispatch.

The base map covers unprefixed, DD and FD instructions. Only that map uses
`specialize`: the macro generates literal dispatch from the encodings so
register and ALU selectors can be folded at build time. CB, DDCB and FDCB
share a smaller map; indexed results may update both memory and a register.
The ED map includes block repeats, aliases and undefined two-fetch operations.
The [arithmetic](src/z80/toolkit/arithmetic.rs) uses the same carry and borrow
operations for bytes and pairs. The recorder runs only in tests.

```sh
mise run test:cpu
cargo build --locked --release -p retroflux-genesis-libretro --features cpu-toolkit --target-dir target/pilot
```

For frozen verification, point a separate trusted local configuration at the
export under `target/pilot/release` and pass it to `mise run lab -- --local
<config> verify`. `mise run verify` rebuilds the default export instead.
The [differential tests](src/z80/toolkit/tests.rs) compare every byte in all
seven opcode spaces, including the exact order and time of bus events.
See the [Z80 comparison](docs/z80-toolkit.md) for frozen replay coverage,
release timings and implementation costs.

## License

The [upstream terms](LICENSE-Genesis-Plus-GX.txt) restrict commercial use
and redistribution. See [port provenance](NOTICE-Genesis-Plus-GX.md) for
file-specific notices. `NOTICE-Retroflux` covers the starter material separately.
