# Gameplay verification

Start with one mode and a single route. Use an approved player and a trusted
reference binary. Capture an observable event from power-on, watch the replay,
then inspect and freeze it. A reference self-match proves reproducibility,
not parity with this emulator.

- `presets/`: source plans for new trials, never generation over approved files.
- `acceptance/`: portable plans and SHA-256 pin manifests for release gates.
- `compatibility/`: broader frozen comparisons, including known differences.
- `diagnostics/`: live observations with explicit blockers, not parity claims.

## Review one pilot per machine

Use one trusted Genesis Plus GX binary. Pin one mode at a time; complete
all three pilots before scaling. These are proposed goals, not observations.

| Mode | Candidate | What to watch for after cold boot | Target games |
| --- | --- | --- | ---: |
| `sms` | Alex Kidd in Miracle World | Move and punch a block in the opening stage | 25 |
| `gg` | Sonic the Hedgehog | Move and jump in the opening stage, inside the LCD viewport | 25 |
| `genesis` | Sonic the Hedgehog | Move and jump in Green Hill Zone | 50 |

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
[project workflow](https://github.com/nchapman/retroflux/blob/19eada9736986bad05ca0400e7838cba22669ae2/docs/projects.md#prepare-a-new-trial)
to install and pin the reviewed inputs.

## Verify

Configure `retroflux.toml` and keep actual inputs and locks in `.retroflux/`.
From the project root, `mise run lab -- suite list` starts empty. Once you
have public plans and pins, run `mise run doctor:public` to validate them.
This checks no private data and fails if no suites are configured.

For acceptance, review the trusted paths in `retroflux.local.toml` first.
The following local checks require real pins, private inputs and trusted
binaries. `doctor` checks readiness without loading cores. `verify` rebuilds
the release export and executes both cores for frozen acceptance replay.

```sh
mise run build:export
mise run doctor
mise run verify
```

No synthetic route counts as game coverage. Keep setup instructions,
measured results and resolved investigations separate.
