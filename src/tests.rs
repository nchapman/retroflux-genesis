#[path = "../examples/profile/image.rs"]
mod image;
use super::*;
use retroflux_sdk::{Content, Load};
use retroflux_state::State;

#[test]
fn valid_digest_does_not_excuse_inconsistent_device_times() {
    for name in ["genesis", "sms", "gg"] {
        let rom = vec![0; 32768];
        let mut core = Load::path(image::cartridge(&rom).unwrap().path())
            .options(&[(SYSTEM, name)])
            .build::<Core>()
            .unwrap();
        let mut original = vec![0; core.state_bytes()];
        core.serialize(&mut original).unwrap();
        let mut bad = original.clone();
        let (body, hash) = bad.split_at_mut(original.len() - DIGEST);
        let (deadline, cpu) = if name == "genesis" {
            (
                HEADER
                    + m68k::M68k::SIZE
                    + z80::Z80::SIZE
                    + mode5::Vdp::SIZE
                    + sound::Sound::SIZE
                    + ym2612::Ym2612::SIZE,
                HEADER,
            )
        } else {
            (
                HEADER + z80::Z80::SIZE + mode4::Vdp::SIZE + sound::Sound::SIZE,
                HEADER,
            )
        };
        for offset in [cpu, deadline] {
            body[offset..offset + 8].copy_from_slice(&(crate::timing::FRAME * 100).to_le_bytes());
        }
        hash.copy_from_slice(blake3::hash(body).as_bytes());
        assert!(core.unserialize(&bad).is_err(), "{name}");
        core.serialize(&mut bad).unwrap();
        assert_eq!(bad, original);
    }
}

#[test]
fn a_time_at_the_end_of_the_clock_is_refused() {
    let mut core = Load::path(image::cartridge(&[0; 32768]).unwrap().path())
        .options(&[(SYSTEM, "sms")])
        .build::<Core>()
        .unwrap();
    let mut state = vec![0; core.state_bytes()];
    core.serialize(&mut state).unwrap();
    let (body, hash) = state.split_at_mut(core.state_bytes() - DIGEST);
    // The video chip's time follows its model.
    body[HEADER + z80::Z80::SIZE + 1..][..8].copy_from_slice(&u64::MAX.to_le_bytes());
    hash.copy_from_slice(blake3::hash(body).as_bytes());
    assert!(core.unserialize(&state).is_err());
}

#[test]
fn special_boards_refuse_states_from_before_they_were_recognized() {
    for (model, old_profile) in [(model::Model::SmsTwo, 1), (model::Model::Gear, 2)] {
        let rom = vec![0; 0x20000];
        let mut kit: catalog::Kit = model.into();
        kit.board = Some(sega8::Board::Msx16k);
        let mut core = Load::path(image::cartridge(&rom).unwrap().path())
            .options(&[(SYSTEM, "sms-ii")])
            .build::<Core>()
            .unwrap();
        core.hardware = Hardware::Eight(Box::new(sms::Sms::new(&rom, kit)));
        let mut state = vec![0; core.state_bytes()];
        core.serialize(&mut state).unwrap();
        core.unserialize(&state).unwrap();
        let (body, hash) = state.split_at_mut(core.state_bytes() - DIGEST);
        body[HEADER - 1] = old_profile;
        hash.copy_from_slice(blake3::hash(body).as_bytes());
        assert!(core.unserialize(&state).is_err(), "{model:?}");
    }
}

#[test]
fn swapped_cartridge_words_are_decoded_before_boot() {
    for header in [b"SEGA GENESIS    ", b"SEGA MEGA DRIVE "] {
        let mut image = vec![0; 0x10000];
        image[0x100..0x110].copy_from_slice(header);
        image[0x190] = b'6';
        image[0..8].copy_from_slice(&[0, 0xff, 0xfe, 0, 0, 0, 2, 0]);
        let normal = Load::path(image::cartridge(&image).unwrap().path())
            .build::<Core>()
            .unwrap();
        for word in image.as_chunks_mut::<2>().0 {
            word.swap(0, 1);
        }
        for system in ["auto", "genesis"] {
            let swapped = Load::path(image::cartridge(&image).unwrap().path())
                .options(&[(SYSTEM, system)])
                .build::<Core>()
                .unwrap();
            let Hardware::Sixteen(md) = &swapped.hardware else {
                panic!("expected Genesis")
            };
            assert_eq!(md.bus.board.read(1), 0xff);
            assert_eq!(md.bus.board.read(0x100), b'S');
            assert_eq!(swapped.hardware.profile(), normal.hardware.profile());
        }
    }
}

#[test]
fn reject_invalid_startup_options_even_if_unused() {
    for option in [SYSTEM, PAD] {
        assert!(
            Load::content(Content::None)
                .options(&[(option, "bad")])
                .build::<Core>()
                .is_err()
        );
    }
}

#[test]
fn ea_window_rejects_legacy_linear_profiles_even_with_the_same_save_size() {
    let mut rom = vec![0; 0x300000];
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    rom[0x182..0x18e].copy_from_slice(b" T-172026-00");
    rom[0x1b0..0x1bc].copy_from_slice(b"RA\xf8\x20\0\x20\0\x01\0\x20\xff\xff");
    reject_legacy_linear_profiles(&rom);
}

#[test]
fn default_sram_rejects_legacy_rom_only_profiles() {
    let mut rom = vec![0; 0x200000];
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    reject_legacy_linear_profiles(&rom);
}

#[test]
fn catalogued_sram_rejects_legacy_rom_only_profiles() {
    let mut rom = vec![0; 0x100000];
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    rom[0x182..0x18e].copy_from_slice(b" T-50286 -00");
    reject_legacy_linear_profiles(&rom);
}

fn reject_legacy_linear_profiles(rom: &[u8]) {
    for (pad, old_profile) in [("3-button", 3), ("6-button", 4)] {
        let mut core = Load::path(image::cartridge(rom).unwrap().path())
            .options(&[(PAD, pad)])
            .build::<Core>()
            .unwrap();
        let mut state = vec![0; core.state_bytes()];
        core.serialize(&mut state).unwrap();
        let (body, hash) = state.split_at_mut(core.state_bytes() - DIGEST);
        body[HEADER - 1] = old_profile;
        hash.copy_from_slice(blake3::hash(body).as_bytes());
        assert!(core.unserialize(&state).is_err());
    }
}

#[test]
fn states_from_another_region_are_refused() {
    let state = |system, region| {
        let mut rom = vec![0; 0x8000];
        rom[..12].copy_from_slice(&[0, 0xff, 0, 0, 0, 0, 2, 0, 0, 0, 0, 0]);
        let options = [(SYSTEM, system), (REGION, region)];
        let core = Load::path(image::cartridge(&rom).unwrap().path())
            .options(&options)
            .build::<Core>()
            .unwrap();
        let mut state = vec![0; core.state_bytes()];
        core.serialize(&mut state).unwrap();
        (core, state)
    };
    for system in ["genesis", "pico", "gg", "sms"] {
        let (mut american, own) = state(system, "usa");
        let (_, foreign) = state(system, "japan");
        assert!(american.unserialize(&foreign).is_err(), "{system}");
        assert!(american.unserialize(&own).is_ok(), "{system}");
    }
}
