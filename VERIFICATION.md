# Frozen acceptance results at `2b82916`

Reference: Genesis Plus GX v1.7.4 `51348f65738b0c75f4b8b4488fbc67645e3769af`.
SDK and Lab: `b7f3b5d`. Scope: [NTSC, no BIOS](ROADMAP.md). These counts
cover the frozen routes, not every cartridge, board or peripheral.

`mise run verify` compared video, audio and AV from cold power-on through the
last frame, with no differing or blocked cases. `suite transitions` checked
reset and full-context replay separately. The final column counts only
recordings with an observed save change and passing battery, ownership and
full-context probes in `suite saves`.

| System | Matched / differing / blocked | Frames | Reset | Full context | Changed saves |
| --- | ---: | ---: | ---: | ---: | ---: |
| Genesis | 50 / 0 / 0 | 102,310 | 50 | 50 | — |
| Game Gear | 25 / 0 / 0 | 65,940 | 25 | 25 | 3 |
| Master System | 25 / 0 / 0 | 46,470 | 25 | 25 | 3 |

All 50 Genesis recordings lacked save RAM. On each 8-bit system, 22 routes
left save RAM unchanged. These skips do not prove persistence. Synthetic
cartridges separately exercise cold persistence, including Genesis SRAM.
`mise run check` includes native/export lifecycle and cross-restore tests.
See [replay instructions](suites/gameplay/README.md#verify) to repeat the checks.

## Controller coverage and host limit

Synthetic probes matched SMS Pause, GG Start and Genesis three- and six-button
reads, including extra buttons, TH sequencing and timeout (64/64 Genesis
comparisons using startup configuration). At `2b82916`, Lab sent ordinary
Joypad and the export could not forward subclasses. Those runs
did not exercise runtime switching; see the ROM-free follow-up below.

## Build and frozen inputs

SHA-256 of the local binaries and each system's `lock.json`:

```text
reference   1bfec64f6fdd3bb7db35a5db148245054dac8afd14d51b6e282a09984c820afe
candidate   41046b1d738d54e3a7494023f602e401e5124a067e0d0dc6fd5a542cd9e24c57
genesis     aa7d069672b1c7079a848c67c85bbc136b2b640e3df21074b12d29563bd54c2f
gg          f180bc72ee5118afaa7f1f1f81ef490eb9841eff9ab63874f6547a6c3783f54a
sms         d2bf091a52f1bda72aa491865d69f38c67bbb5d9b9a8d2b382a0f2dcc7a9abf8
```

Lab reports separate identities for these builds:

```text
reference   b8f7330b915fa60d359e8fb6194d0bd802dd8ae412b7d08e7671c5a07f4335d9
candidate   8b0fc8d37d0fb17d91550c48cd4bc349899621c02656b2d28d9c90001436bef2
```

## ROM-free follow-up (SDK 5f0edbb)

These checks are separate from the historical replay above. The source for
pad IDs, polling and TH reads is Genesis Plus GX `51348f65738b0c75f4b8b4488fbc67645e3769af`,
`libretro/libretro.c` and `core/input_hw/gamepad.c` (Eke-Eke; see the
[port notice](NOTICE-Genesis-Plus-GX.md) and [noncommercial license](LICENSE-Genesis-Plus-GX.txt)).

- `tests/controls.rs` exercises header and startup defaults, live selection,
  extended buttons and timeout. `libretro/tests/parity.rs` calls the exported
  controller setter with IDs 257, 513 and 1. A synthetic 68000 guest records
  the third TH low on both ports (released: `33` vs `30` hex). The test
  compares native and exported output, RAM and snapshots across switches,
  reset, restore and reload. Uniform v2 profiles retain their tags; mixed
  types have distinct tags for each port order. State never overrides the host.
- Restore checks length, digest, cartridge and profile before device decode.
  Both machine readers validate local values and finish before assigning any
  live field; the fixture checks its column before assignment. The parity
  test rejects an invalid final reset-clock field with a recomputed digest,
  checks unchanged state and saves, then runs against an uninterrupted witness.
  The same lifecycle covers parallel SRAM guest writes, state-only ownership,
  full-context replay and cold reload on all three systems. This tests the
  core ABI, not a frontend's policy after `retro_unserialize` returns false.
- **Serial EEPROM was outside this earlier verification.** In the
  same GX revision, `core/cart_hw/eeprom_i2c.c` uses a product/mapper table
  plus an `RA` fallback (`0xe8` at `0x1b2` or end minus start below two);
  `md_cart.c` selects SPI for T-5740 and `sms_cart.c` selects Game Gear
  93C46 by CRC. No obvious I²C or 93C46 table title matches the public
  Genesis or GG acceptance plans. Titles alone cannot exclude a board or
  header fallback. Current `libretro/tests/parity.rs` checks synthetic
  Genesis guests for the split VA20 ROM wiring, EA mirrored SRAM between
  mask ROMs, Sega X24C01 (board ID and `RA` detection), EA X24C01, the
  Acclaim 16M and 32M wirings with one- and two-byte addresses, the
  Codemasters wiring with and without a J-Cart, a Menacer game, and a board
  whose SRAM is known only by ID. Each runs through both adapters, including
  writes and a cold read of host-restored storage. `src/genesis.rs` checks
  mid-byte state and page wrap. `tests/controls.rs` drives J-Cart players 3
  and 4 and a Justifier through the public host. Lab cannot send light gun
  input, so gun aiming has no comparison with the reference. These tests do
  not establish support for SPI or private save-file formats.
- `src/svp/tests.rs` checks SVP instructions, memory ports, polling loops and
  cell views; `src/genesis.rs` checks its registers, DMA delay and schedule,
  and the parity test exchanges snapshots with the DSP mid-loop. Outside the
  frozen suites, *Virtua Racing* (USA) matched the reference on every channel
  in six scripted runs: 20,000 frames of attract mode and five of 9,000
  frames with menus and racing.
