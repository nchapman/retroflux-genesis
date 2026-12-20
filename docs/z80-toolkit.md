# Z80 toolkit comparison

The opt-in [Z80](../src/z80/toolkit.rs) uses 32 base, nine ED and four CB
families. DD and FD select an index register, not a separate instruction
table. The [common fetch path](../src/z80.rs) also handles repeated prefixes,
refresh, HALT and interrupt boundaries. DDCB and FDCB fetch the displacement
and final byte without an extra refresh. An indexed BIT reads only; other
indexed CB instructions can write memory and a plain register.

This is a modified Rust port of Genesis Plus GX `core/z80/z80.c` at
`51348f65738b0c75f4b8b4488fbc67645e3769af`. See the [port notice](../NOTICE-Genesis-Plus-GX.md)
and the full credits and file-specific terms in `src/z80.rs`. No Sega or
Z80 implementation was moved into the shared SDK.

## What was checked

Base checkout `f33f945` plus the opt-in implementation, SDK and Lab
`cfabb3361fd1290c7b9dca87a47558fff5119ec8`. Stock is the default. Both
release exports matched the same [pinned reference and frozen locks](../VERIFICATION.md#build-and-frozen-inputs)
on video, audio and AV from power-on. Counts below are **per build**, not
combined. Lifecycle counts are for the opt-in export.

| System | Matched / differing / blocked | Frames | Reset | Full context | Changed saves |
| --- | ---: | ---: | ---: | ---: | ---: |
| Master System | 25 / 0 / 0 | 46,470 | 25 | 25 | 3 |
| Game Gear | 25 / 0 / 0 | 65,940 | 25 | 25 | 3 |
| Genesis | 50 / 0 / 0 | 102,310 | 50 | 50 | — |

The six changed saves passed ownership, full-context and cold restart probes.
The other 44 eight-bit routes had no observed save change. None of the 50
Genesis recordings had save RAM; only synthetic lifecycle tests exercise
Genesis SRAM. The Lab no-content conformance probe tests the export, not Z80
execution. See [replay instructions](../suites/gameplay/README.md#verify) and
[build selection](../README.md#opt-in-z80-interpreter).

Local SHA-256 digests:

```text
Cargo.lock  e2000c869f207f7e3335735405e7fd8c918967e74f201729f886c204f3eb935d
stock       a5036e34ec8e4cb0fcf92f15df6a31c6cbcc1403038f99427a7296b24741933e
cpu-toolkit faaada9a72f73dc2e3828d913ad509bf89c2564a66d22d0bc07618363a154c93
```

`mise run test:cpu` compares every opcode byte in seven spaces from four
starting states (7,168 comparisons), plus multi-step cases. The probe checks
all CPU fields and ordered bus events, including data-phase deadlines. It
counts handwritten decoder entries independently of the encoding maps so
accidental fallback fails even when the effects match. Arithmetic tests cover
all byte pairs and carry inputs for all eight accumulator operations, plus
recorded 16-bit carry, borrow and signed overflow at boundary values.

## Native timing

Apple M4 Max, macOS arm64, Rust 1.99.0. Build `cargo build --locked --release
--example bench` twice with separate target directories, once with default
features and once with `--features cpu-toolkit`. For each suite, pipe the same
private `suite workload --suite NAME --json` export to each `bench --workload`
binary. No profiling features. Alternate which build runs first across six
pairs. For each route take the median of `100 × (toolkit_ns / stock_ns − 1)`
using `elapsed_ns`. The benchmark separately checks output, final serialized
state and persistent data on a fresh machine. All digests matched.

| System | Median route time change | Fastest to slowest change | Faster routes |
| --- | ---: | ---: | ---: |
| Master System | −4.53% | −10.14% to +0.89% | 24 / 25 |
| Game Gear | −4.81% | −8.04% to +1.10% | 23 / 25 |
| Genesis | −1.60% | −3.71% to +0.80% | 47 / 50 |

The unweighted median across 100 routes was −2.82%. No route exceeded +2%.
These are whole-machine times, not isolated CPU speedups. Ten eight-bit
routes were used while selecting dispatch; this is not a fresh holdout or a
cross-platform result. The release benchmark executable grew by 18,320 bytes.

The straightforward checked decoder took about 10–11% longer than stock on
the initial eight-bit sample. Generating literal arms from the base map and
inlining the operand helpers removed that cost without a handwritten 256-byte
list. This did **not** make the implementation smaller: roughly 371 nonblank,
non-comment production lines in the toolkit modules versus 344 in the
stock-only handler functions, excluding common machinery. The benefits here
are checked coverage and named fields, not less code to maintain.
