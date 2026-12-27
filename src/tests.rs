use super::*;
use retroflux_state::State;

#[test]
fn valid_digest_does_not_excuse_inconsistent_device_times() {
    for name in ["genesis", "sms", "gg"] {
        let rom = vec![0; 32768];
        let mut core = Core::load_configured(Content::Bytes(&rom), &[(SYSTEM, name)]).unwrap();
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
            body[offset..offset + 8].copy_from_slice(&(FRAME * 100).to_le_bytes());
        }
        hash.copy_from_slice(blake3::hash(body).as_bytes());
        assert!(core.unserialize(&bad).is_err(), "{name}");
        core.serialize(&mut bad).unwrap();
        assert_eq!(bad, original);
    }
}

#[test]
fn swapped_cartridge_words_are_decoded_before_boot() {
    for header in [b"SEGA GENESIS    ", b"SEGA MEGA DRIVE "] {
        let mut image = vec![0; 0x10000];
        image[0x100..0x110].copy_from_slice(header);
        image[0x190] = b'6';
        image[0..8].copy_from_slice(&[0, 0xff, 0xfe, 0, 0, 0, 2, 0]);
        let normal = Core::load(Content::Bytes(&image)).unwrap();
        for word in image.as_chunks_mut::<2>().0 {
            word.swap(0, 1);
        }
        for system in ["auto", "genesis"] {
            let swapped =
                Core::load_configured(Content::Bytes(&image), &[(SYSTEM, system)]).unwrap();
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
        assert!(Core::load_configured(Content::None, &[(option, "bad")]).is_err());
    }
}
