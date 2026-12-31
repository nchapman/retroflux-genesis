# Gameplay verification

Run `mise run verify` against the original and [shared acceptance](#shared-acceptance)
routes. Start debugging with one reported suite and case. Only use the pilot
instructions for new coverage. Reference self-match proves reproducibility,
not parity with this emulator.

- `presets/`: source plans for new trials, never generation over approved files.
- `acceptance/`: portable plans and SHA-256 pin manifests for release gates.

## Pinned reference and pilots

The reference is the macOS ARM64 `genesis_plus_gx_libretro.dylib` from the
[official nightly directory](https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/),
reported as v1.7.4 [51348f6](https://github.com/ekeeke/Genesis-Plus-GX/tree/51348f65738b0c75f4b8b4488fbc67645e3769af).
The directory moves; check the extracted binary against `retroflux.toml`.
Build flags are not independently known. Observe the upstream
[license and notices](https://github.com/ekeeke/Genesis-Plus-GX/blob/51348f65738b0c75f4b8b4488fbc67645e3769af/LICENSE.txt);
no core or game data is redistributed here.

Each original mode explicitly selects hardware, NTSC-U and 60 Hz with boot ROM,
SMS FM, filters, frameskip, lock-on and expanded Game Gear view disabled.
Genesis uses the reference's MAME YM2612 setting. The `genesis` mode in
`retroflux.toml` sets `retroflux_genesis_audio_filter=disabled` for candidate
replay, not the Model 1 low-pass used by default for everyday play.
Keep the reference's Joypad Auto behavior for these routes; the pilot results
do not establish coverage of the extra six-button controls or battery saves.

| Mode | AI pilot | Observed frame | Replay observation |
| --- | --- | ---: | --- |
| `sms` | Alex Kidd in Miracle World | 900 | Alex reached the lower right ledge and cleared blocks. |
| `gg` | Sonic the Hedgehog | 780 | Sonic is airborne over a gap with four rings. |
| `genesis` | Sonic the Hedgehog | 1440 | Sonic rolls over the bridge with 18 rings. |

Each pilot ran 1,920 frames. These are reference self-matches, not candidate
results. The GG and Genesis checkpoint previews diverged from live execution;
use standalone Lab `playtest --preview replay --player model --env-file .env`
with the case's exact choices, budget, options and goal in a fresh trial when
this happens. The model still chooses every action. Never retain inputs from
a diverging preview or replay.

## Frozen coverage

The pinned reference matched its own video, audio and AV metadata on all
100 original reviewed routes: 25 SMS (46,470 frames), 25 GG (65,940) and 50 Genesis
(102,310). Each plan records the observed event and frame per case. See
[Verify](#verify) for offline replay and [candidate results at `2b82916`](../../VERIFICATION.md)
for the separate parity, controller and persistence checks. A reference
self-match alone proves none of these. When adding routes:

1. Confirm the exact revision before accepting a title. Check the Alex Kidd
   reissue and the international English Game Gear Sonic in particular.
   A region label alone does not establish timing or controller behavior.
2. Select one cartridge per ZIP and identify the member bytes, not the
   container. Check `.sms`, `.gg` and `.md` dispatch on the reference.
   The SDK candidate requires a full path. The native benchmark and profiler
   stage verified member bytes as a neutral `.bin` before loading, so check
   ambiguous input separately and pin the startup machine where needed.
3. Record the resolved region, boot ROM policy, geometry, frame rate,
   audio rate and pad mapping. Verify SMS Pause versus GG Start, and
   exercise the Genesis six-button handshake separately from the Sonic pilot.
4. Include save-writing cases as the suites grow. Record live save lengths
   at load and after writes; verify erased tails and restart without relying
   on frontend behavior specific to the reference core name.

## Capture and promote

Only after the mode, preset, trusted paths and approved decision service
are ready, set `MODE`, `CASE`, a fresh `TRIAL` name and `DECISION_URL` locally:

```sh
mise run lab -- --local retroflux.local.toml suite generate --mode "$MODE" \
  --case "$CASE" --trial "$TRIAL" --player model --endpoint "$DECISION_URL"
mise run lab -- --local retroflux.local.toml suite inspect --trial "$TRIAL"
```

Watch the replay and record the observed event and frame. Retry menu-only
runs in a fresh trial. Freeze only after review, then replay offline on the
reference. Freezing does not promote a trial; follow the
[project workflow](https://github.com/nchapman/retroflux/blob/b6e28c7e5c8a34e2c0f70a4aa0071c7bad9da032/docs/projects.md#prepare-a-new-trial)
to install and pin the reviewed inputs.

## Shared acceptance

The five additional locks require video, stereo audio and AV metadata to
match from power-on through the last frame. They add 300 routes, not 300
distinct titles. Case IDs can repeat across suites. For example:

```sh
mise run build:export
mise run lab -- --local retroflux.local.toml suite run --suite shared-segacd --case sonic-cd
```

Lab exits 1 for differences and 2 for blocked checks. Report both. Use
`mise run lab -- suite list` to check existing pins before restoring anything.

| Suite | Routes | Library directory | Example case |
| --- | ---: | --- | --- |
| `shared-genesis` | 100 | Sega Genesis | `sonic-md` |
| `shared-sms` | 60 | Master System | `alex-kidd` |
| `shared-gg` | 60 | Game Gear | `sonic-gg` |
| `shared-sg1000` | 40 | SG-1000 | `star-jacker` |
| `shared-segacd` | 40 | Sega CD | `sonic-cd` |

Configure `paths.content` as the parent of those directories and map the
US BIOS under `[paths.firmware]` as in [the example](../../retroflux.local.example.toml).
Lab checks the BIOS size and BLAKE3 against the plan. The shared Game Gear
profile forces native GG mode; SG-1000 forces its model with SMS FM off.
The CD profile uses the USA region and disables the audio filter.
For the native cartridge profiler, continue selecting an original suite
explicitly (for example, `suite workload --suite genesis --json`). Lab's
native workload v1 cannot represent the CD firmware. Use libretro replay,
not that profiler, for the full gate.

For **new** workspaces only, restore from the sibling
[Retroflux SDK corpus at 89f5a67](https://github.com/nchapman/retroflux-sdk/tree/89f5a67b81629aa1133f30fd260a24df1c7f2566/regressions).
Do not copy a central lock: the port plans mark the first pilot fast.
Lab uses the approved review IDs and refuses to publish a different lock.

```sh
(
  set -eu
  umask 077
  mkdir -p .retroflux/gameplay
  for id in genesis sms gg sg1000 segacd; do
    src=../retroflux-sdk/regressions/$id
    dir=.retroflux/gameplay/shared-$id
    mkdir "$dir"
    cp -R "$src/recordings" "$dir/"
    cp "$src/baseline.json" "$dir/review.json"
    mise run lab -- --local retroflux.local.toml suite freeze --suite "shared-$id"
  done
)
```

## Verify

Use frozen inputs, **not generation**. Run `mise run lab -- suite list` and
`mise run doctor:public` to check the three configured suites (`sms`, `gg`,
`genesis`) before collecting private inputs. A pilot alone is not a release gate.

For each suite, obtain the matching private bundle from the recording owner:

```text
.retroflux/gameplay/<suite>/
  lock.json
  recordings/<case>.rfr
  roms/<exact content name from plan>
```

The `roms` directory can link to the authorized collection for that mode.
A content root in local configuration does not substitute for the recorded
workspace. Keep filenames, recording checksums and lock bytes intact. Check
the public plan and lock against `suites/gameplay/acceptance/<suite>.sha256`
from the project root with `shasum -a 256 -c`. Stop on any difference.
Never repair a missing private input by changing a pin.

For acceptance, review the trusted paths in `retroflux.local.toml` first.
The following local checks require real pins, private inputs and trusted
binaries. `doctor` checks readiness without loading cores. `verify` rebuilds
the release export and executes both cores for frozen acceptance replay.

```sh
mise run build:export
mise run doctor
mise run lab -- --local retroflux.local.toml suite run --suite sms --case alex-kidd
mise run lab -- --local retroflux.local.toml suite run --suite gg --case sonic-gg
mise run lab -- --local retroflux.local.toml suite run --suite genesis --case sonic-md
mise run verify
mise run lab -- --local retroflux.local.toml suite transitions --group acceptance
```

Run transitions **after** complete gameplay parity. Check per-probe
counts, not only exit status: reset and full-context replay must cover
every route. The project sets host-owned saves and checks `system`
on restore and during replay. The `sms` and `gg` suites each require at
least three save-writing routes. Check writes, state ownership and cold restart:

```sh
mise run lab -- --local retroflux.local.toml suite saves --suite sms
mise run lab -- --local retroflux.local.toml suite saves --suite gg
```

If frozen gameplay never writes a save, use a separate authorized persistence
fixture and report that gap; do not relabel skipped probes as successes.

No synthetic route counts as game coverage. Keep setup instructions,
measured results and resolved investigations separate.
