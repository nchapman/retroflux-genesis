# Historical Z80 toolkit comparison

These instructions, feature names and measurements describe the pilot
before the single-interpreter migration. Use `fe4680d`, the parent of
`7f302e6`, to reproduce them.

The [opt-in Z80](https://github.com/nchapman/retroflux-genesis/blob/fe4680d4edb2bbb0ae7160450ce3821c06f5d624/src/z80.rs)
uses 32 base, nine ED and four CB families. DD and FD select an index register,
not a separate instruction table. The common fetch path also handles repeated prefixes,
refresh, HALT and interrupt boundaries. DDCB and FDCB fetch the displacement
and final byte without an extra refresh. An indexed BIT reads only; other
indexed CB instructions can write memory and a plain register.

This is a modified Rust port of Genesis Plus GX `core/z80/z80.c` at
`51348f65738b0c75f4b8b4488fbc67645e3769af`. See the [port notice](../NOTICE-Genesis-Plus-GX.md)
and the full credits and file-specific terms in `src/z80.rs`. No Sega or
Z80 implementation was moved into the shared SDK.

The maps bind register selectors as bytes (`dst:b3`) and direction bits
as booleans (`dec:bool`). Compile-time checks list the base prefixes and
defined ED ranges independently of the handlers. The shared byte-pair
iterator supplies ALU test inputs; the guest still checks its own flags,
including the undocumented X/Y bits and parity versus overflow.

## What was checked

Base checkout `06ff228` plus typed operands and shared checks, SDK and Lab
`a13f4aeeb9d5aae8702a282fd0ba77e21ead0495`. Stock is the default. Both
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
[current CPU execution](../README.md#cpu-execution).

Local SHA-256 digests:

```text
Cargo.lock  57c1f21cb6c43da2679f3c4adf3383de5b31e1751251512e73fef55cb337169d
stock       ed97119d562c4f6f39ba6f208cea0e114123eb9d0dbff28bc672a7be4b8e80d8
cpu-toolkit 164b65a1c24e682ed6eff46cd26d59a0667d03bc9c77950a3d5b74026c1a3f83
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
| Master System | −3.92% | −8.70% to −0.41% | 25 / 25 |
| Game Gear | −4.20% | −7.70% to −0.47% | 25 / 25 |
| Genesis | not completed | — | — |

The timing run stopped before saving the Genesis results. The earlier
100-route median of −2.82% belongs to `06ff228`, not this refinement.
These are whole-machine times, not isolated CPU speedups. Ten eight-bit
routes were used while selecting dispatch; this is not a fresh holdout or a
cross-platform result. The release benchmark executable grew by 18,144 bytes.

The straightforward checked decoder took about 10–11% longer than stock on
the initial eight-bit sample. Generating literal arms from the base map and
inlining the operand helpers removed that cost without a handwritten 256-byte
list. This did **not** make the implementation smaller: roughly 358 nonblank,
non-comment production lines in the toolkit modules versus 344 in the
stock-only handler functions, excluding common machinery. The benefits here
are checked coverage and named fields, not less code to maintain.
