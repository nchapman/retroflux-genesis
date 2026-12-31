//! Load CD images and cartridges from real files, with the BIOS and device
//! files that a frontend finds.
use native_retroflux_genesis::Core;
use retroflux_sdk::host::AvSink;
use retroflux_sdk::{AvInfo, CoreError, Load, NativeSession};
use retroflux_test_host::TestHost;
use std::path::Path;

#[path = "support/cd.rs"]
mod cd;
use cd::{bios, disc, set};

const REGIONS: [(u8, &str); 3] = [
    (0, "bios_CD_U.bin"),
    (0xa1, "bios_CD_J.bin"),
    (0x64, "bios_CD_E.bin"),
];
/// Where the backup cartridge starts in save memory, after the unit's own.
const CARTRIDGE: usize = 0x2000;

fn load(path: &Path, firmware: &[(&str, &[u8])]) -> Result<TestHost<Core>, CoreError> {
    TestHost::load(Load::path(path).firmware(firmware))
}

/// Run every region's BIOS that a frontend could have.
fn run(path: &Path) -> TestHost<Core> {
    let files = REGIONS.map(|(_, name)| (name, bios(name.as_bytes()[8])));
    let files = files.each_ref().map(|(name, bytes)| (*name, &bytes[..]));
    let mut host = load(path, &files).unwrap();
    host.run_frames(3).unwrap();
    host
}

fn work_ram(host: &mut TestHost<Core>) -> [u8; 2] {
    host.session().system_ram()[..2].try_into().unwrap()
}

#[test]
fn a_disc_starts_the_bios_of_its_region() {
    let folder = tempfile::tempdir().unwrap();
    for (region, name) in REGIONS {
        let mut host = run(&disc(folder.path(), "game", region));
        assert_eq!(work_ram(&mut host)[0], name.as_bytes()[8], "{name}");
    }
}

#[test]
fn a_missing_bios_is_named() {
    let folder = tempfile::tempdir().unwrap();
    for (region, name) in REGIONS {
        let error = load(&disc(folder.path(), "game", region), &[])
            .err()
            .unwrap();
        assert!(error.to_string().contains(name), "{error}");
    }
}

#[test]
fn a_playlist_starts_its_first_disc() {
    let folder = tempfile::tempdir().unwrap();
    disc(folder.path(), "one", 0xa1);
    disc(folder.path(), "two", 0x64);
    let list = folder.path().join("game.m3u");
    std::fs::write(&list, "#EXTM3U\n\none.cue\ntwo.cue\n").unwrap();
    assert_eq!(work_ram(&mut run(&list))[0], b'J');
}

#[test]
fn playlist_and_companion_sheet_share_the_first_discs_state() {
    let folder = tempfile::tempdir().unwrap();
    let sub = folder.path().join("discs");
    std::fs::create_dir(&sub).unwrap();
    let sheet = disc(&sub, "game", 0xa1);
    let state = run(&sheet).capture_state().unwrap();
    let list = folder.path().join("game.m3u");
    for entry in ["game.cue", "game.bin"] {
        std::fs::write(
            &list,
            format!("\u{feff}#EXTM3U\ndiscs/{entry}\nmissing.cue\n"),
        )
        .unwrap();
        run(&list).restore_state(&state).unwrap();
    }
    // Same BIOS and header, different TOC.
    let file = std::fs::OpenOptions::new()
        .write(true)
        .open(sub.join("game.bin"))
        .unwrap();
    file.set_len(301 * 2048).unwrap();
    assert!(run(&list).restore_state(&state).is_err());
}

#[test]
fn a_file_that_is_not_a_disc_is_refused() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("game.iso");
    std::fs::write(&path, [0x55; 4096]).unwrap();
    let error = load(&path, &[]).err().unwrap();
    assert!(error.to_string().contains("not a Sega CD image"), "{error}");
}

#[test]
fn backup_memory_is_formatted_and_survives_a_reload() {
    let folder = tempfile::tempdir().unwrap();
    let path = disc(folder.path(), "game", 0);
    let mut host = run(&path);
    assert_eq!(work_ram(&mut host)[1], 0, "a new cartridge is empty");
    let save = host.save_ram().unwrap();
    for end in [CARTRIDGE, save.len()] {
        assert_eq!(&save[end - 32..end - 21], b"SEGA_CD_ROM");
    }
    assert_eq!(save[CARTRIDGE], 0x5a);

    let mut host = run(&path);
    host.restore_save_ram(&save).unwrap();
    host.reset().unwrap();
    host.run_frames(3).unwrap();
    assert_eq!(work_ram(&mut host)[1], 0x5a);
}

/// The same program as a BIOS, on a cartridge.
fn cartridge(name: u8) -> Vec<u8> {
    let mut rom = bios(name);
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    rom
}

fn run_cartridge(
    rom: &[u8],
    option: &str,
    files: &[(&str, &[u8])],
) -> Result<TestHost<Core>, CoreError> {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("game.md");
    std::fs::write(&path, rom).unwrap();
    let options = [("retroflux_genesis_lock_on", option)];
    let mut host = TestHost::load(Load::path(&path).options(&options).firmware(files))?;
    host.run_frames(3).unwrap();
    Ok(host)
}

#[test]
fn a_bios_on_a_cartridge_starts_with_an_empty_drive() {
    let mut rom = cartridge(b'C');
    rom[0x180..0x182].copy_from_slice(b"BR");
    let mut host = run_cartridge(&rom, "disabled", &[]).unwrap();
    assert_eq!(work_ram(&mut host)[0], b'C');
    let drive = host.session_mut().disc_drive().unwrap();
    assert_eq!((drive.count(), drive.selected()), (0, None));
    let save = host.save_ram().unwrap();
    assert_eq!(save[CARTRIDGE], 0x5a, "the unit's backup cartridge works");
}

#[test]
fn a_lock_on_device_needs_its_file_and_keeps_its_own_states() {
    let device = &bios(b'G')[..0x8000];
    let files = [("ggenie.bin", device)];
    let error = run_cartridge(&cartridge(0), "game-genie", &[])
        .err()
        .unwrap();
    assert!(error.to_string().contains("ggenie.bin"), "{error}");

    let mut alone = run_cartridge(&cartridge(0), "disabled", &files).unwrap();
    assert_eq!(work_ram(&mut alone)[0], 0);
    let mut locked = run_cartridge(&cartridge(0), "game-genie", &files).unwrap();
    assert_eq!(work_ram(&mut locked)[0], b'G');
    let state = locked.capture_state().unwrap();
    locked.restore_state(&state).unwrap();
    assert!(alone.restore_state(&state).is_err());
}

/// Load a cartridge from a folder with every region's BIOS or none.
fn beside(folder: &Path, rom: &[u8], with_bios: bool) -> TestHost<Core> {
    let path = folder.join("game.md");
    std::fs::write(&path, rom).unwrap();
    if with_bios {
        run(&path)
    } else {
        let mut host = load(&path, &[]).unwrap();
        host.run_frames(3).unwrap();
        host
    }
}

/// A Sega CD's own backup memory, without a cartridge's.
const INTERNAL: usize = 0x2000;

/// How much save memory there is besides the cartridge's own 64 KiB.
fn unit_save(host: &mut TestHost<Core>) -> usize {
    host.save_ram().unwrap().len() - 0x10000
}

#[test]
fn a_disc_beside_a_cartridge_goes_in_a_unit_below_it() {
    let folder = tempfile::tempdir().unwrap();
    let mut alone = beside(folder.path(), &cartridge(b'C'), true);
    disc(folder.path(), "game", 0);
    let mut host = beside(folder.path(), &cartridge(b'C'), true);
    assert_eq!(work_ram(&mut host)[0], b'C', "the cartridge starts");
    assert_eq!(unit_save(&mut host), INTERNAL);

    let state = host.capture_state().unwrap();
    host.restore_state(&state).unwrap();
    assert!(alone.restore_state(&state).is_err());

    let mut host = beside(folder.path(), &cartridge(b'C'), false);
    assert_eq!(work_ram(&mut host)[0], b'C', "it can start without a BIOS");
    assert_eq!(unit_save(&mut host), 0);
}

#[test]
fn a_cartridge_that_asks_for_a_unit_gets_an_empty_one() {
    let folder = tempfile::tempdir().unwrap();
    // What it lists, and whether it means that.
    for (devices, unit) in [(&b"JC"[..], true), (b"J6", false), (b"OJKRPTBVFCA", false)] {
        let mut rom = cartridge(b'C');
        rom[0x190..0x190 + devices.len()].copy_from_slice(devices);
        let mut host = beside(folder.path(), &rom, true);
        assert_eq!(
            unit_save(&mut host),
            if unit { INTERNAL } else { 0 },
            "{devices:?}"
        );
    }
}

#[test]
fn a_cartridges_own_save_memory_comes_first() {
    let folder = tempfile::tempdir().unwrap();
    let mut rom = cartridge(b'C');
    rom[0x190..0x192].copy_from_slice(b"JC");
    rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\x00\x20\x00\x01\x00\x20\x3f\xff");
    let code = [0x13fc, 0x5a, 0x20, 1, 0x60fe]; // MOVE.B #$5A,$200001; BRA to self
    for (to, word) in rom[0x200..].chunks_mut(2).zip(code) {
        to.copy_from_slice(&u16::to_be_bytes(word));
    }
    let mut host = beside(folder.path(), &rom, true);
    let mut save = host.save_ram().unwrap();
    let own = save.len() - INTERNAL;
    assert!(own > 0);
    assert!(save[..2].contains(&0x5a));
    assert_eq!(&save[save.len() - 32..save.len() - 21], b"SEGA_CD_ROM");

    // Both parts come back.
    save[own - 1] = 1;
    save[own] = 2;
    host.restore_save_ram(&save).unwrap();
    host.run_frames(1).unwrap();
    assert!(host.save_ram().unwrap() == save);
}

#[test]
fn a_cartridge_ignores_a_disc_that_it_cannot_use() {
    let folder = tempfile::tempdir().unwrap();
    let sheet = folder.path().join("game.cue");
    let audio = "FILE game.bin BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nREM LOOP\n";
    for text in ["FILE gone.bin BINARY\n", audio] {
        std::fs::write(folder.path().join("game.bin"), [0; 2352 * 200]).unwrap();
        std::fs::write(&sheet, text).unwrap();
        let mut host = beside(folder.path(), &cartridge(b'C'), true);
        assert_eq!(work_ram(&mut host)[0], b'C');
        assert_eq!(unit_save(&mut host), 0, "{text}");
    }
}

/// Keeps what the core tells the player.
#[derive(Default)]
struct Messages(Vec<String>);

impl AvSink for Messages {
    fn configure(&mut self, _: AvInfo) -> bool {
        true
    }

    fn message(&mut self, text: &str, _: u32) -> bool {
        self.0.push(text.into());
        true
    }
}

type Player =
    TestHost<Core, retroflux_test_host::VideoCount, retroflux_test_host::AudioCount, Messages>;

fn play(path: &Path) -> Player {
    play_with(path, &[])
}

fn play_with(path: &Path, options: &[(&str, &str)]) -> Player {
    let bios = bios(b'U');
    let files = REGIONS.map(|(_, name)| (name, &bios[..]));
    let session = NativeSession::load(Load::path(path).options(options).firmware(&files)).unwrap();
    let mut player = TestHost::from_session(
        session,
        Default::default(),
        Default::default(),
        Messages::default(),
    );
    player.run_frames(3).unwrap();
    player
}

/// Choose from the disc option. Returns what the player is told.
fn choose(player: &mut Player, value: &str) -> String {
    let session = player.session_mut();
    session.set_option("retroflux_genesis_disc", value).unwrap();
    player.run_frames(1).unwrap();
    std::mem::take(&mut player.av.0).join(" ")
}

#[test]
fn resending_live_options_never_replays_a_disc_command() {
    let folder = tempfile::tempdir().unwrap();
    let key = "retroflux_genesis_disc"; // The only live option.
    let mut player = play_with(&set(folder.path()), &[(key, "open")]);
    let first = player.capture_state().unwrap();
    player.session_mut().set_options(&[(key, "open")]).unwrap();
    player.run_frames(1).unwrap();
    assert!(player.av.0.is_empty());
    assert!(!player.session_mut().disc_drive().unwrap().ejected());
    assert_eq!(choose(&mut player, "2"), "Disc 2 inserted.");
    player.restore_state(&first).unwrap();
    player.session_mut().set_options(&[(key, "2")]).unwrap();
    player.run_frames(1).unwrap();
    assert!(player.av.0.is_empty());
    let drive = player.session_mut().disc_drive().unwrap();
    assert_eq!((drive.selected(), drive.ejected()), (Some(0), false));
    assert_eq!(choose(&mut player, "open"), "Disc tray open.");
}

#[test]
fn a_malformed_remembered_disc_is_not_treated_as_missing() {
    let folder = tempfile::tempdir().unwrap();
    let list = set(folder.path());
    let second = folder.path().join("two.cue");
    std::fs::write(&second, "not a cue sheet").unwrap();
    let firmware = bios(b'U');
    let mut host = load(&list, &[("bios_CD_U.bin", &firmware)]).unwrap();
    let session = host.session_mut();
    assert!(
        session
            .set_initial_disc(1, second.to_str().unwrap())
            .is_err()
    );
    assert_eq!(session.disc_drive().unwrap().selected(), Some(0));
}

#[test]
fn a_missing_remembered_disc_falls_back_only_at_startup() {
    let folder = tempfile::tempdir().unwrap();
    let list = set(folder.path());
    let firmware = bios(b'U');
    let mut host = load(&list, &[("bios_CD_U.bin", &firmware)]).unwrap();
    let session = host.session_mut();
    // A later hint supersedes even a successful earlier one.
    let second = folder.path().join("two.cue");
    session
        .set_initial_disc(1, second.to_str().unwrap())
        .unwrap();
    assert_eq!(session.disc_drive().unwrap().selected(), Some(1));
    let missing = folder.path().join("three.cue");
    session
        .set_initial_disc(2, missing.to_str().unwrap())
        .unwrap();
    let drive = session.disc_drive().unwrap();
    assert_eq!(
        (drive.count(), drive.selected(), drive.ejected()),
        (3, Some(0), false)
    );
    session.set_disc_ejected(true).unwrap();
    assert!(session.select_disc(Some(2)).is_err());
    let drive = session.disc_drive().unwrap();
    assert_eq!((drive.selected(), drive.ejected()), (Some(0), true));
}

#[test]
fn native_disc_selection_preserves_the_playlist_and_legacy_menu() {
    let folder = tempfile::tempdir().unwrap();
    let list = set(folder.path());
    let second = folder.path().join("two.cue");
    let bios = bios(b'U');
    let files = [("bios_CD_U.bin", &bios[..])];
    let options = [("retroflux_genesis_disc", "open")];
    let load = Load::path(&list).options(&options).firmware(&files);
    let (session, key) = NativeSession::load_with_metadata(load, Core::save_identity).unwrap();
    let mut host = TestHost::recording(session);
    let session = host.session_mut();
    let drive = session.disc_drive().expect("a loaded Sega CD");
    assert_eq!(
        (drive.count(), drive.selected(), drive.ejected()),
        (3, Some(0), false)
    );
    assert_eq!(drive.image(1).unwrap().path, second.to_str());
    session
        .set_initial_disc(1, second.to_str().unwrap())
        .unwrap();
    assert_eq!(session.disc_drive().unwrap().selected(), Some(1));
    assert!(session.select_disc(None).is_err());
    host.run_frames(1).unwrap();
    let state = host.capture_state().unwrap();
    let (session, reloaded) = NativeSession::load_with_metadata(load, Core::save_identity).unwrap();
    assert_eq!(key, reloaded);
    let (_, separate) = NativeSession::load_with_metadata(
        Load::path(&second).firmware(&files),
        Core::save_identity,
    )
    .unwrap();
    assert_ne!(key, separate, "the standalone disc has a different TOC");
    let mut other = TestHost::recording(session);
    other.restore_state(&state).unwrap();
    let session = other.session_mut();
    session.set_disc_ejected(true).unwrap();
    assert!(session.select_disc(Some(2)).is_err(), "missing file");
    let drive = session.disc_drive().unwrap();
    assert!(drive.ejected());
    assert_eq!(drive.selected(), Some(1));
    session.select_disc(None).unwrap();
    session.set_disc_ejected(false).unwrap();
    assert_eq!(session.disc_drive().unwrap().selected(), None);
    session.set_option("retroflux_genesis_disc", "1").unwrap();
    assert_eq!(session.disc_drive().unwrap().selected(), Some(0));
}

#[test]
fn native_disc_control_only_offers_slots_that_fit_in_a_snapshot() {
    let folder = tempfile::tempdir().unwrap();
    disc(folder.path(), "game", 0);
    let list = folder.path().join("game.m3u");
    std::fs::write(&list, "game.cue\n".repeat(16)).unwrap();
    let mut host = play(&list);
    let session = host.session_mut();
    assert_eq!(session.disc_drive().unwrap().count(), 15);
    session.set_disc_ejected(true).unwrap();
    assert!(session.select_disc(Some(15)).is_err());
    session.select_disc(Some(14)).unwrap();
    session.set_disc_ejected(false).unwrap();
    let state = host.capture_state().unwrap();
    let mut other = play(&list);
    other.restore_state(&state).unwrap();
    assert_eq!(
        other.session_mut().disc_drive().unwrap().selected(),
        Some(14)
    );
}

#[test]
fn the_player_opens_the_tray_and_changes_discs() {
    let folder = tempfile::tempdir().unwrap();
    let mut player = play(&set(folder.path()));
    assert_eq!(choose(&mut player, "status"), "", "that is the default");
    for (value, told) in [
        ("open", "Disc tray open."),
        ("open", ""), // Frontends can send the same choice again.
        ("2", "Disc 2 inserted."),
        ("open", "Disc tray open."),
        ("empty", "Disc tray empty."),
        ("open", "Disc tray open."),
        ("1", "Disc 1 inserted."),
        ("status", "Disc 1 inserted."),
    ] {
        assert_eq!(choose(&mut player, value), told, "{value}");
    }
}

#[test]
fn a_disc_that_does_not_open_leaves_the_tray_open() {
    let folder = tempfile::tempdir().unwrap();
    let mut player = play(&set(folder.path()));
    choose(&mut player, "open");
    assert!(choose(&mut player, "3").contains("can't open three.cue"));
    assert!(choose(&mut player, "4").contains("there is no disc 4"));
    assert_eq!(choose(&mut player, "status"), "Disc tray open.");
    assert_eq!(choose(&mut player, "2"), "Disc 2 inserted.");
}

#[test]
fn states_bring_back_the_disc_or_the_open_tray() {
    let folder = tempfile::tempdir().unwrap();
    let list = set(folder.path());
    let mut player = play(&list);
    let mut states = vec![(player.capture_state().unwrap(), "Disc 1 inserted.")];
    for (value, told) in [
        ("open", "Disc tray open."),
        ("2", "Disc 2 inserted."),
        ("open", "Disc tray open."),
        ("empty", "Disc tray empty."),
    ] {
        choose(&mut player, value);
        states.push((player.capture_state().unwrap(), told));
    }
    let mut other = play(&list);
    // Go through them so that every kind follows another.
    for step in [1, 2, 3] {
        for i in 0..states.len() {
            let (state, told) = &states[i * step % states.len()];
            for player in [&mut player, &mut other] {
                player.restore_state(state).unwrap();
                assert_eq!(player.capture_state().unwrap(), *state);
                assert!(choose(player, "8").contains("there is no disc 8"));
                assert_eq!(choose(player, "status"), *told);
            }
        }
    }

    // One with a disc that is gone changes nothing.
    std::fs::remove_file(folder.path().join("two.bin")).unwrap();
    player.restore_state(&states[0].0).unwrap();
    assert!(player.restore_state(&states[2].0).is_err());
    assert_eq!(player.capture_state().unwrap(), states[0].0);
}

#[test]
fn damaged_states_are_refused_but_ones_with_the_old_hash_load() {
    let folder = tempfile::tempdir().unwrap();
    let mut player = play(&disc(folder.path(), "game", 0));
    let state = player.capture_state().unwrap();
    player.run_frames(1).unwrap();
    let later = player.capture_state().unwrap();
    assert_ne!(state, later);

    let hash = state.len() - 32;
    for at in [8, 500, hash / 2, hash - 1, hash, state.len() - 1] {
        let mut damaged = state.clone();
        damaged[at] ^= 1;
        assert!(player.restore_state(&damaged).is_err(), "{at}");
        assert_eq!(player.capture_state().unwrap(), later, "{at}");
    }

    let mut old = state.clone();
    old[8..10].copy_from_slice(&2u16.to_le_bytes());
    let digest = blake3::hash(&old[..hash]);
    old[hash..].copy_from_slice(digest.as_bytes());
    player.restore_state(&old).unwrap();
    assert_eq!(player.capture_state().unwrap(), state);
}

#[test]
fn a_lone_disc_can_be_taken_out_and_put_back() {
    let folder = tempfile::tempdir().unwrap();
    let mut player = play(&disc(folder.path(), "game", 0));
    choose(&mut player, "open");
    choose(&mut player, "empty");
    choose(&mut player, "open");
    assert_eq!(choose(&mut player, "1"), "Disc 1 inserted.");
}

#[test]
fn a_console_without_a_drive_says_so() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("game.md");
    std::fs::write(&path, cartridge(b'C')).unwrap();
    let mut player = play(&path);
    assert!(player.session_mut().disc_drive().is_none());
    assert_eq!(
        choose(&mut player, "open"),
        "This console has no disc drive."
    );
}
