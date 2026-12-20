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
comparisons using startup configuration). Select `retroflux_genesis_pad`
before loading. Lab sends ordinary Joypad. The pinned SDK export does not
propagate post-load libretro device subclasses 257 and 513 to the machine.
Forcing a pad via that callback remains **blocked**; startup selection and
ordinary Joypad replays are not evidence for callback support.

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
