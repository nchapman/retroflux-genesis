# Retroflux MD

Play Sega Genesis (Mega Drive), Sega CD, Pico, Master System, Game Gear and SG-1000 games with this Rust port of [Genesis Plus GX](NOTICE-Genesis-Plus-GX.md) for libretro and Retroflux.

[Download v0.4.0](https://github.com/nchapman/retroflux-md/releases/tag/v0.4.0) · Technical preview · Non-commercial use only

**Upgrading from Retroflux Genesis?** Frontends see Retroflux MD as a new
core. Load `retroflux_md_libretro` and reselect your settings: option names
now start with `retroflux_md_`.

## Quick start

Choose from six builds: Linux x86-64, Linux ARM64 (glibc 2.28+), Linux ARMv7,
macOS ARM64, Windows x86-64 and Android ARM64.

1. Download the core ZIP for your frontend’s platform and CPU. Verify it
   against `SHA256SUMS` before extracting it.
2. Load `retroflux_md_libretro` (`.dll`, `.dylib` or `.so`) in a matching
   libretro frontend. In RetroArch, put the library in **Cores** and the
   `.info` file in **Core Info**.
3. Open your own cartridge image (`.md`, `.gen`, `.bin`, `.sms`, `.gg` or
   `.sg`), which runs on the kind of console it was
   sold for ([Settings](#settings)). **Only [Sega CD](#sega-cd) needs a
   BIOS.** The file
   extension selects the system, except on Windows or through a symbolic link
   with another extension: rename the file or choose the system in
   [Settings](#settings) there. For `.bin`, `auto` reads the header; if that
   is missing or lacks a region code, it checks for Z80 startup code and
   Master System Pause or Game Gear Start handling. If detection fails or picks the wrong
   system, choose the system in [Settings](#settings) and reload.

Without content, the core displays a moving bar and plays a stereo tone.
v0.2.1 has NTSC timing only. In v0.3.0, European games run at 50 Hz with PAL
timing. The core also emulates the Mark III, the Japanese Master System and their
FM sound, which is on for the games that Genesis Plus GX lists. It also
recognizes the Korean and other special 8-bit boards that Genesis Plus GX lists,
and the libretro pointer draws in Terebi Oekaki. The few Master System
cartridges that need a Genesis with the Power Base Converter get one, but
Mode 5 graphics don't work there. SG-1000 and Sega CD now have [acceptance routes](ROADMAP.md); Pico has boot coverage only.

Save states only load on the console model that made them. For a Master System
state from before the core had a second model, set the system to `sms`. States
also need the same region, frame rate and FM setting. For a state from v0.2.1,
set the region to `usa`, and for the Master System also set FM to `disabled`.
Light gun, paddle and Sports Pad games and games on the special 8-bit boards
can't load such states.

## Sega CD

Put the BIOS for the disc's region in the frontend's system folder:

| Discs | File (128 KiB) |
| --- | --- |
| Japan | `bios_CD_J.bin` |
| Americas | `bios_CD_U.bin` |
| Europe | `bios_CD_E.bin` |

Open one of these. Unpack zipped discs first.

- A `.chd`.
- A `.cue` with its `.bin`, `.wav` or `.ogg` files. Ogg files must be 44.1 kHz
  stereo Vorbis.
- An `.iso` or `.bin` data track. Numbered `.ogg` or `.wav` files beside it are
  its audio tracks, such as `game 02.ogg` and `game 03.ogg` for `game.iso`.
- An `.m3u` playlist for a game with several discs. The first disc determines
  the BIOS and save identity, even if the frontend resumes on another disc.

For the CD player's graphics on a CD+G disc, put its subcode beside it in a
`.sub` file with the same name. This doesn't work with a `.chd`.

### Changing discs

Use the frontend's disc controls to open the tray, select an image and close
it. The playlist is fixed during play. Disc control exposes the first 15
entries, the limit of the save-state format. If the frontend remembers a later
entry with missing files, the game starts on the first disc. A malformed
image still fails to load. During play, a failed selection leaves the tray
open and the selection unchanged.

If the frontend has no disc controls, use the `retroflux_md_disc` option
during play. Choose `open`, unless the game opens the tray itself, and then the
disc's number in the playlist, up to `8`. `empty` closes the tray without a disc,
and `status` tells what is in it. The option gives commands and doesn't follow
the drive. Loading a game or restoring a state doesn't repeat the last command.
To repeat one, choose `status` first.

Save states remember the disc and can only load while its files are there.

### Files and saves

Use standalone CD CHDs (versions 3–5). The reader now checks hunk checksums
where present and rejects damaged layouts and cyclic references. For CUE and
M3U, use UTF-8 text and regular files, not links. Number CUE tracks from 01
in order, with a valid `INDEX 01` for each. Keep track files beside the sheet,
even if its `FILE` names contain old directory paths. Playlists can name up to
99 discs in their own folder or subfolders; use `/` separators and no `..` or
nested playlists. Only the first image needs to be present.

A cartridge dump of a BIOS (`.md` or `.bin`) starts with an empty drive, to play
with its CD player. BIOS files from the Wondermega, X'Eye and CDX work too, with
their own volume control.

Save RAM holds the console's 8 KiB, then a 512 KiB backup cartridge. The
core doesn't support 32X discs.

### With a cartridge

A cartridge can use a Sega CD below the console, for its sound or a disc's
music. Give the disc the cartridge's name in the same folder: `game.cue` or
`game.chd` beside `game.md`. Cartridges whose header asks for a Sega CD get one
with an empty drive if there is no disc, and also find a `game.iso`.

Finding a disc this way works on macOS, Linux and Android.

This needs the BIOS for the cartridge's region. Without it, or if the disc can't
be opened, the cartridge plays alone. States only load with the same disc and
BIOS. Save RAM holds the cartridge's own, then the console's 8 KiB.

Music for a MegaSD, whose cue sheets have `REM LOOP` lines, isn't supported.
Seven games by Codemasters and others list every accessory in their header; they
play alone, although Genesis Plus GX gives them a Sega CD.

## Settings

Set these core options before loading a game. Only the disc can change during play:

| Option | Values |
| --- | --- |
| `retroflux_md_system` | `auto` (default: file extension, then header, then startup code), `sms` (first model), `sms-ii`, `mark-iii`, `gg`, `gg-sms` (Game Gear in Master System mode), `power-base` (a Genesis with the Power Base Converter), `sg-1000`, `sg-1000-ii`, `sg-1000-ii-ram`, `genesis`, `pico` |
| `retroflux_md_pad` | `auto` (default, reads the Genesis header), `3-button`, `6-button` |
| `retroflux_md_region` | `auto` (default: the disc, the cartridge header or a list of games), `usa`, `japan`, `europe` |
| `retroflux_md_video` | `auto` (default: 50 Hz for Europe, 60 Hz elsewhere), `60hz`, `50hz` |
| `retroflux_md_sms_fm` | `auto` (default: on for games that use it and on Japanese consoles), `enabled`, `disabled` |
| `retroflux_md_audio_filter` | `low-pass` (default), `disabled` |
| `retroflux_md_lock_on` | `disabled` (default), `game-genie`, `action-replay`, `sonic-and-knuckles`; see [Lock-on devices](#lock-on-devices) |
| `retroflux_md_disc` | `status` (default), `open`, `empty`, `1` to `8`; see [Changing discs](#changing-discs) |

On Genesis, switch either port during play to MD Joypad 3 Button (257) or
6 Button (513). RetroPad (1) returns that port to the startup choice.
Soft reset keeps the selection.

In v0.3.0, Genesis, Sega CD and Master System offer these controllers:

| Controller | 3-button or only choice | 6-button |
| --- | --- | --- |
| Genesis pad | 257 | 513 |
| Master System pad | 769 | |
| 4-Way Play (Genesis; takes both ports) | 1025 | 1281 |
| Team Player | 1537 | 1793 |
| Master Tap | 2049 | |
| Mouse | 2305 | |
| XE-1AP | 2561 | |
| Menacer (Genesis port 2) | 2817 | |
| Justifiers (Genesis port 2) | 3073 | |
| Light Phaser | 3329 | |
| Paddle | 3585 | |
| Sports Pad | 3841 | |
| Graphic Board | 4097 | |
| Nothing connected | 4353 | |

A choice that does not fit the console or port leaves the default there.
Players are counted in port order: a tap takes four, a pair of Justifiers two
and anything else one. A J-Cart's own two ports come last.

Load a save state with the same controllers connected as when it was made.
States that earlier `main` builds made in Sega CD gun games no longer load.

In v0.3.0, Codemasters J-Cart games read players 3 and 4 from ports 3 and 4.
Games made for the Menacer or Konami Justifier, on cartridge or disc, find that gun on port 2 (and
the second Justifier on port 3). Guns use the libretro light gun coordinates,
trigger, Aux A, Aux B and Start. Selecting a pad on port 2 unplugs the gun;
RetroPad (1) restores it.

Master System games made for the Light Phaser, Paddle or Sports Pad find that
controller on port 1. Aim with the libretro light gun, and turn the paddle or
ball with the left analog stick. Select MS Joypad 2 Button (769) to use a pad instead.
Games for the 3-D glasses show only one eye's picture.

Sega Pico cartridges are recognized by their header. The pen follows the
libretro pointer; touch or left-click to press it. Right-click for the red
button and use the wheel to turn pages. On a pad, A presses the pen, B the red
button, and L and R turn pages. Recorded speech is silent, as it is in Genesis
Plus GX. Unlike there, games are still told that it plays, so the ones that wait
for it carry on.

**v0.2.1 uses unfiltered audio.** In v0.3.0, native and libretro builds apply
Model 1 low-pass filtering to the final Genesis stereo mix at the Genesis
Plus GX default strength (60%) without changing sample timing. Master System,
Game Gear and the no-content test ignore the filter.

## Saves

**To restore a v0.2.1 Genesis state on v0.3.0, set the filter to `disabled`
before loading the cartridge.** Filtered states include the last stereo pair;
`disabled` retains the original format. Restore with the same filter, cartridge
and effective pad types in the same ports. Reselect the pads if necessary;
a rejected restore leaves the core playable.

Save RAM belongs to the host. Restore both state and save RAM for a full
replay. Parallel SRAM is supported. In v0.3.0, the core also supports
EA mirrored SRAM between two ROM chips, Game Gear 93C46 and the serial
EEPROMs on Genesis Sega, EA, Acclaim and Codemasters boards. The Genesis core
checks board IDs as well as the backup header. *Virtua Racing*'s SVP chip is emulated; its older states won't load.

For Genesis images up to 2 MiB without a backup declaration or recognized
board, v0.3.0 maps 64 KiB of SRAM at `$200000`. This exposes save RAM even
on games that never write it. Older states made with the wrong mapper won't
load on these boards, the special boards below, EA mirrored SRAM, serial EEPROM or Codemasters
boards. The same applies to J-Cart and light gun games, and to parallel SRAM
that fills only part of its 64 KiB bank: states now keep the rest of that bank.
Save files for boards that already saved correctly are unchanged, except
that homebrew with page registers and ROMs over 4 MB, *Super Street Fighter II*
aside, now keep all 64 KiB. See the
[ROM-free evidence and limits](VERIFICATION.md#rom-free-follow-up-sdk-5f0edbb).

## Special cartridges

v0.3.0 runs the Genesis cartridge boards that Genesis Plus GX knows:

- ROMs up to 10 MB, and 512 KiB pages chosen through `$A130F1`–`$A130FF`
- The copy protection and page switches of 71 mostly unlicensed cartridges,
  recognized by checksum, and *Super Mario World 64*
- Multi-game cartridges, including the Radica consoles' ROMs
- Homebrew that saves to flash or SPI EEPROM, and the SF-001, SF-002 and
  SF-004 boards

Apart from *VS Puyo Puyo Sun*, these are tested with generated ROMs against
Genesis Plus GX, not with the games. Three things that it supports are missing:
the MegaSD's extra features, MP3 music from cartridges with a YX5200 chip (they
play without it) and Sega's license screen before a game.

## Lock-on devices

In v0.3.0, a Genesis cartridge can go through another device. Put your own copy
of its ROM in the frontend's system folder, then choose it with
`retroflux_md_lock_on`:

| Device | Files |
| --- | --- |
| `game-genie` | `ggenie.bin` (32 KiB) |
| `action-replay` | `areplay_64k.bin` for a Pro, or `areplay_32k.bin` for the first model |
| `sonic-and-knuckles` | `sk.bin` (2 MiB) and `sk2chip.bin` (256 KiB, *Sonic 2*'s changes) |

Genesis Plus GX calls either Action Replay file `areplay.bin`: copy it to the
name for its size. **If any of these files has another size, no game loads
until you remove it.**

- Enter Game Genie codes on its own screen. Reset returns there.
- The Action Replay starts games but doesn't apply its codes, because its switch
  is off, as in Genesis Plus GX for libretro.
- *Sonic & Knuckles* takes ordinary cartridges up to 4 MiB. Those on special
  boards play alone.

Save states only load with the same device and the same ROM in it. Save files
don't depend on the device.

## Build and test

For a ROM-free build, install mise, Python 3 and a C compiler/linker. On
Debian or Ubuntu, also install `pkg-config`, `libasound2-dev` and `libudev-dev`.
Review [mise.toml](mise.toml), then run from the repository root:

```sh
mise trust
mise install
mise run check
mise run build:export
```

`check` verifies formatting, runs Clippy, builds docs and code, and runs tests.
`build:export` builds the locked workspace in release mode.
Find the library in `target/release/` (macOS and Linux add a `lib` prefix).
See [quality checks](docs/quality.md) for export tests, metadata generation,
transaction diagnostics, coverage, audits and benchmarks.

## Verification

**Public:** `mise run doctor:public` checks suite plans and pins without
private assets. Neither CI nor `check` proves gameplay parity.

**Private:** [Frozen replay](suites/gameplay/README.md#verify) requires
trusted cores, games, the US Sega CD BIOS, recordings and locks. Copy `retroflux.local.example.toml`
to `retroflux.local.toml` and review every path. After `build:export`, run
`mise run doctor` to check readiness without loading cores. `mise run verify`
rebuilds the candidate and runs all 400 acceptance routes. See [shared acceptance](suites/gameplay/README.md#shared-acceptance) for setup and focused replays. In v0.3.0, Genesis
replay explicitly disables filtering to match the reference.

The original 100 acceptance routes passed again at `f2bcbf4`: 25 Master System,
25 Game Gear and 50 Genesis. None of the Genesis recordings exercised save
RAM. See the [earlier report](VERIFICATION.md) for coverage limits. Keep
private inputs, binaries, saves and credentials out of Git.

## CPU execution

[Master System and Game Gear](src/sms.rs) and [Genesis](src/genesis.rs) share
one [Retroflux SDK](https://github.com/nchapman/retroflux-sdk/blob/d8d51d9d1b6ef8e4c197e51a0093dd13b701de80/CORE_SDK.md)
[adapter](src/lib.rs). The [libretro export](libretro/) runs the same machines.
See [PLAN.md](PLAN.md) for the architecture.

The [Z80](src/z80.rs) runs as the main CPU on Master System and Game Gear
and the secondary CPU on Genesis. Both it and the [68000](src/m68k.rs)
use checked instruction maps. The machine owns timed bus operations and
interrupts.

The Z80 base map covers unprefixed, DD and FD instructions. The toolkit
specializes it at build time. CB, DDCB and FDCB share a smaller map;
indexed results may update both memory and a register. The ED map includes
block repeats, aliases and undefined two-fetch operations.

Run `mise run test:cpu` for release library tests.
The [Z80 pilot comparison](docs/z80-toolkit.md) records
the earlier two-interpreter experiment, not the current build.

## License

The [upstream terms](LICENSE-Genesis-Plus-GX.txt) prohibit sale and commercial
use. Redistribution of modified versions requires complete source, including
components, subject to the system exception. Retain the notices. See
[port provenance](NOTICE-Genesis-Plus-GX.md) for file-specific terms and
[NOTICE-Retroflux](NOTICE-Retroflux) for the starter material.
