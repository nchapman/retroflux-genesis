//! Model 1 output stage, driven by a synthetic PSG tone.
use native_retroflux_genesis::Core;
use retroflux_sdk::{Content, Emulator};
use retroflux_test_host::TestHost;

const FILTER: &str = "retroflux_genesis_audio_filter";

fn tone() -> Vec<u8> {
    let mut rom = vec![0; 0x200];
    rom[..8].copy_from_slice(&[0, 0xff, 0xff, 0, 0, 0, 2, 0]);
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    // A board known to have no save RAM keeps the original ROM-only profile.
    rom[0x182..0x18e].copy_from_slice(b" 00001051-00");
    for value in [0x85, 0x08, 0x90] {
        rom.extend([0x13, 0xfc, 0, value, 0, 0xc0, 0, 0x11]); // MOVE.B #value,$c00011
    }
    rom.extend([0x60, 0xfe]);
    rom
}

#[test]
fn disabled_keeps_the_unfiltered_v2_snapshot() {
    let rom = tone();
    let mut original =
        TestHost::<Core>::load_with_options(Content::Bytes(&rom), &[(FILTER, "disabled")]).unwrap();
    original.run_frames(1).unwrap();
    let checkpoint = original.capture_state().unwrap();
    assert_eq!(
        blake3::hash(&checkpoint).to_hex().as_str(),
        "bbe874ac95aaa6858394493ecaf3e8797e30bc63684e1e4a0540144622714dd2"
    );
    let mut disabled =
        TestHost::<Core>::load_with_options(Content::Bytes(&rom), &[(FILTER, "disabled")]).unwrap();
    disabled.restore_state(&checkpoint).unwrap();
    let start = original.audio.samples().len();
    original.run_frames(1).unwrap();
    disabled.run_frames(1).unwrap();
    assert_eq!(&original.audio.samples()[start..], disabled.audio.samples());
}

#[test]
fn low_pass_is_startup_only() {
    let option = Core::OPTIONS.iter().find(|o| o.key == FILTER).unwrap();
    assert_eq!(option.default, "low-pass");
    assert_eq!(option.values, ["low-pass", "disabled"]);
    assert!(Core::STARTUP_ONLY_OPTIONS.contains(&FILTER));
    let rom = tone();
    assert!(Core::load_configured(Content::Bytes(&rom), &[(FILTER, "EQ")]).is_err());
    let direct = Core::load(Content::Bytes(&rom)).unwrap();
    let explicit = Core::load_configured(Content::Bytes(&rom), &[(FILTER, "low-pass")]).unwrap();
    assert_eq!(direct.state_bytes(), explicit.state_bytes());
    let mut host = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    assert!(host.session().set_option(FILTER, "disabled").is_err());
}

#[test]
fn stereo_history_continues_across_frames_and_restore() {
    let rom = tone();
    let mut raw =
        TestHost::<Core>::load_with_options(Content::Bytes(&rom), &[(FILTER, "disabled")]).unwrap();
    let filtered = || {
        TestHost::<Core>::load_with_options(Content::Bytes(&rom), &[(FILTER, "low-pass")]).unwrap()
    };
    let mut wet = TestHost::<Core>::load(Content::Bytes(&rom)).unwrap();
    raw.run_frames(2).unwrap();
    wet.run_frames(1).unwrap();
    let start = wet.audio.samples().len();
    assert_ne!(wet.audio.samples()[start - 1].left, 0);
    let checkpoint = wet.capture_state().unwrap();
    wet.run_frames(1).unwrap();
    assert_eq!(raw.audio.samples().len(), wet.audio.samples().len());
    assert_ne!(raw.audio.samples(), wet.audio.samples());
    let mut previous = 0_i64;
    for (input, output) in raw.audio.samples().iter().zip(wet.audio.samples()) {
        previous = (previous * 39321 + i64::from(input.left) * 26215).div_euclid(65536);
        assert_eq!(i64::from(output.left), previous);
        assert_eq!(output.left, output.right);
    }
    let mut resumed = filtered();
    resumed.restore_state(&checkpoint).unwrap();
    resumed.run_frames(1).unwrap();
    assert_eq!(resumed.audio.samples(), &wet.audio.samples()[start..]);
    let dry_state = raw.capture_state().unwrap();
    let wet_state = wet.capture_state().unwrap();
    assert_eq!(wet_state.len(), dry_state.len() + 4);
    assert_eq!(
        &wet_state[..dry_state.len() - 32],
        &dry_state[..dry_state.len() - 32]
    );
    assert!(raw.restore_state(&wet_state).is_err());
    assert!(wet.restore_state(&dry_state).is_err());
    assert_eq!(wet.capture_state().unwrap(), wet_state);
}

#[test]
fn other_hardware_ignores_the_filter() {
    let mut rom = vec![0; 0x8000];
    rom[..6].copy_from_slice(&[0x3e, 0x90, 0xd3, 0x7f, 0x18, 0xfe]);
    rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    for region in [None, Some(4), Some(6)] {
        let content = if let Some(region) = region {
            rom[0x7fff] = region << 4 | 0xc;
            Content::Bytes(&rom)
        } else {
            Content::None
        };
        let mut raw =
            TestHost::<Core>::load_with_options(content, &[(FILTER, "disabled")]).unwrap();
        let mut wet = TestHost::<Core>::load(content).unwrap();
        raw.run_frames(1).unwrap();
        wet.run_frames(1).unwrap();
        assert!(raw.audio.samples().iter().any(|s| s.left != 0));
        assert_eq!(raw.audio.samples(), wet.audio.samples());
        assert_eq!(raw.capture_state().unwrap(), wet.capture_state().unwrap());
    }
}
