# Gameplay verification

Start with one mode and a single route. Use an approved player and a trusted
reference binary. Capture an observable event from power-on, watch the replay,
then inspect and freeze it. A reference self-match proves reproducibility,
not parity with this emulator.

- `presets/`: source plans for new trials, never generation over approved files.
- `acceptance/`: portable plans and SHA-256 pin manifests for release gates.
- `compatibility/`: broader frozen comparisons, including known differences.
- `diagnostics/`: live observations with explicit blockers, not parity claims.

## Pinned reference and pilots

The reference is the macOS ARM64 `genesis_plus_gx_libretro.dylib` from the
[official nightly directory](https://buildbot.libretro.com/nightly/apple/osx/arm64/latest/),
reported as v1.7.4 [51348f6](https://github.com/ekeeke/Genesis-Plus-GX/tree/51348f65738b0c75f4b8b4488fbc67645e3769af).
The directory moves; check the extracted binary against `retroflux.toml`.
Build flags are not independently known. Observe the upstream
[license and notices](https://github.com/ekeeke/Genesis-Plus-GX/blob/51348f65738b0c75f4b8b4488fbc67645e3769af/LICENSE.txt);
no core or game data is redistributed here.

Each mode explicitly selects hardware, NTSC-U and 60 Hz with boot ROM,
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

All 100 reviewed routes matched the pinned reference on video, audio and
AV metadata: 25 SMS (46,470 frames), 25 GG (65,940) and 50 Genesis (102,310).
See [Verify](#verify) to replay them offline. Each plan records the observed
event and frame per case. These runs do not prove candidate parity, extra
pad inputs or persistence. Keep these checks separate:

1. Confirm the exact revision before accepting a title. Check the Alex Kidd
   reissue and the international English Game Gear Sonic in particular.
   A region label alone does not establish timing or controller behavior.
2. Select one cartridge per ZIP and identify the member bytes, not the
   container. Check `.sms`, `.gg` and `.md` dispatch on the reference.
   The SDK candidate receives bytes, not the filename. Pin an explicit
   startup machine choice per mode and test ambiguous input separately.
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
[project workflow](https://github.com/nchapman/retroflux/blob/5f0edbb64e400f819bf04ff0456f3364cce81fd8/docs/projects.md#prepare-a-new-trial)
to install and pin the reviewed inputs.

## Verify

Implementation agents use frozen inputs, **not generation**. The release
target is 100 games (25 SMS, 25 Game Gear, 50 Genesis). Expected suite IDs: `sms`, `gg`, `genesis`.
Check `mise run lab -- suite list` and `mise run doctor:public`. An empty
project or missing manifest means the handoff is incomplete. Do not turn
a pilot into a passing release gate by itself.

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
on restore and during replay. For suites with measured save coverage and
a configured save minimum, run `mise run lab -- --local retroflux.local.toml suite saves --suite NAME`
and require the write, state ownership and cold restart to be exercised.
If frozen gameplay never writes a save, use a separate authorized persistence
fixture and report that gap; do not relabel skipped probes as successes.

No synthetic route counts as game coverage. Keep setup instructions,
measured results and resolved investigations separate.
