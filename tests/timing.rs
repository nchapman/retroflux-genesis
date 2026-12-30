//! European consoles draw 313 lines at 50 Hz, with a slightly slower clock.
mod support;

use native_retroflux_genesis::Core;
use retroflux_sdk::{Content, Emulator, Load};
use retroflux_test_host::TestHost;

const VIDEO: &str = "retroflux_genesis_video";
const REGION: &str = "retroflux_genesis_region";
const SYSTEM: &str = "retroflux_genesis_system";

/// Beep on the PSG and the FM chip, then store the VDP status forever.
fn genesis() -> Vec<u8> {
    let mut rom = vec![0; 0x200];
    rom[..8].copy_from_slice(&[0, 0xff, 0xff, 0, 0, 0, 2, 0]);
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    for value in [0x85, 0x08, 0x90] {
        rom.extend([0x13, 0xfc, 0, value, 0, 0xc0, 0, 0x11]); // MOVE.B #value,$c00011
    }
    rom.extend([0x33, 0xf9, 0, 0xc0, 0, 4, 0, 0xff, 0, 0]); // MOVE.W $c00004,$ff0000
    rom.extend([0x60, 0xf4]);
    rom
}

/// Beep, then count forever in $C000.
fn master_system() -> Vec<u8> {
    let mut rom = vec![0; 0x8000];
    let program = [
        0x3e, 0x85, 0xd3, 0x7f, 0x3e, 0x08, 0xd3, 0x7f, 0x3e, 0x90, 0xd3, 0x7f, // OUT ($7F),n
        0x21, 0, 0xc0, 0x34, 0x18, 0xfd, // LD HL,$C000; INC (HL); JR -3
    ];
    rom[..program.len()].copy_from_slice(&program);
    rom
}

fn host(system: &str, choices: &[(&str, &str)]) -> TestHost<Core> {
    let rom = if system == "genesis" {
        genesis()
    } else {
        master_system()
    };
    let choices: Vec<_> = [(SYSTEM, system)]
        .into_iter()
        .chain(choices.iter().copied())
        .collect();
    support::host_with::<Core>(Content::Bytes(&rom), &choices).unwrap()
}

#[test]
fn a_european_console_plays_fifty_longer_frames_a_second() {
    for system in ["genesis", "sms", "gg", "sg-1000"] {
        let mut host = host(system, &[(REGION, "europe")]);
        host.run_frames(50).unwrap();
        let rate = host.session().av_info().frames_per_second;
        assert!((rate - 49.7015).abs() < 0.001, "{system}: {rate}");
        let samples = host.audio.samples().len() as f64;
        assert!((samples - 44_100. / rate * 50.).abs() < 2., "{system}");
    }
}

#[test]
fn the_frame_rate_can_be_switched_without_changing_the_clock() {
    for (region, video, expected) in [("europe", "60hz", 59.3762), ("usa", "50hz", 50.1590)] {
        let host = host("genesis", &[(REGION, region), (VIDEO, video)]);
        let rate = host.session().av_info().frames_per_second;
        assert!((rate - expected).abs() < 0.001, "{region} {video}: {rate}");
    }
    let unnamed = support::host::<Core>(Content::Bytes(&genesis())).unwrap();
    let rate = unnamed.session().av_info().frames_per_second;
    assert!((rate - 59.9227).abs() < 0.001, "{rate}");
}

#[test]
fn a_genesis_game_can_read_the_frame_rate() {
    for (video, pal) in [("60hz", 0), ("50hz", 1)] {
        let mut host = host("genesis", &[(VIDEO, video)]);
        host.run_frames(2).unwrap();
        assert_eq!(host.session().system_ram()[1] & 1, pal, "{video}");
    }
}

#[test]
fn a_snapshot_continues_exactly_but_only_at_the_same_rate() {
    for system in ["genesis", "sms"] {
        let choices = [(REGION, "europe")];
        let mut original = host(system, &choices);
        original.run_frames(3).unwrap();
        original.reset().unwrap();
        original.run_frames(1).unwrap();
        let state = original.capture_state().unwrap();
        let start = original.audio.samples().len();
        original.run_frames(5).unwrap();

        let mut restored = host(system, &choices);
        restored.restore_state(&state).unwrap();
        restored.run_frames(5).unwrap();
        assert_eq!(&original.audio.samples()[start..], restored.audio.samples());
        assert_eq!(
            original.capture_state().unwrap(),
            restored.capture_state().unwrap()
        );

        let mut slower = host(system, &[(REGION, "europe"), (VIDEO, "60hz")]);
        assert!(slower.restore_state(&state).is_err(), "{system}");
    }
}

#[test]
fn the_frame_rate_is_chosen_before_loading() {
    assert!(
        Core::OPTIONS
            .iter()
            .any(|o| o.key == VIDEO && o.startup_only)
    );
    assert!(
        Load::content(Content::None)
            .options(&[(VIDEO, "55hz")])
            .build::<Core>()
            .is_err()
    );
}
