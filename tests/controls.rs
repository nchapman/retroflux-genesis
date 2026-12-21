//! Synthetic guests report port reads and interrupt delivery through work RAM.
use native_retroflux_genesis::Core;
use retroflux_sdk::{Button, Content};
use retroflux_test_host::TestHost;

fn frame<'a>(host: &'a mut TestHost<Core>, held: &[Button]) -> &'a [u8] {
    host.input
        .push(held.iter().map(|b| ((0, b.control()), 1)).collect());
    host.run_frames(1).unwrap();
    host.session().system_ram()
}

fn z80_probe(region: u8) -> TestHost<Core> {
    let mut rom = vec![0; 0x8000];
    rom[0x7ff0..0x7ff8].copy_from_slice(b"TMR SEGA");
    rom[0x7fff] = region << 4 | 0xc;
    rom[..10].copy_from_slice(&[
        0x21, 0x01, 0xc0, // LD HL,$c001 (NMI counter)
        0xdb, 0x00, // IN A,($00)
        0x32, 0x02, 0xc0, // LD ($c002),A
        0x18, 0xf9, // JR back to IN
    ]);
    rom[0x66..0x69].copy_from_slice(&[0x34, 0xed, 0x45]); // INC (HL); RETN
    TestHost::load(Content::Bytes(&rom)).unwrap()
}

#[test]
fn sms_pause_delivers_one_nmi_per_press() {
    let mut host = z80_probe(4);
    assert_eq!(frame(&mut host, &[])[1], 0);
    assert_eq!(frame(&mut host, &[Button::Start])[1], 1);
    assert_eq!(frame(&mut host, &[Button::Start])[1], 1);
    assert_eq!(frame(&mut host, &[])[1], 1);
    assert_eq!(frame(&mut host, &[Button::Start])[1], 2);
}

#[test]
fn game_gear_start_is_active_low_on_port_zero_without_nmi() {
    let mut host = z80_probe(6);
    assert_eq!(&frame(&mut host, &[])[1..3], &[0, 0xc0]);
    assert_eq!(&frame(&mut host, &[Button::Start])[1..3], &[0, 0x40]);
    assert_eq!(&frame(&mut host, &[Button::Start])[1..3], &[0, 0x40]);
    assert_eq!(&frame(&mut host, &[])[1..3], &[0, 0xc0]);
}

const PAD: &str = "retroflux_genesis_pad";

fn genesis_probe(peripherals: &[u8], pad: &str, timeout: bool) -> TestHost<Core> {
    let mut rom = vec![0; 0x200];
    rom[..4].copy_from_slice(&0x00ff_ff00_u32.to_be_bytes());
    rom[4..8].copy_from_slice(&0x200_u32.to_be_bytes());
    rom[0x100..0x110].copy_from_slice(b"SEGA MEGA DRIVE ");
    rom[0x190..0x190 + peripherals.len()].copy_from_slice(peripherals);

    // Set TH high before enabling output, so direction setup isn't a pulse.
    let mut code = vec![
        0x13fc, 0x40, 0xa1, 0x0003, // MOVE.B #$40,$a10003
        0x13fc, 0x40, 0xa1, 0x0009, // MOVE.B #$40,$a10009
    ];
    let scan = code.len();
    code.extend([0x207c, 0xff, 0x0000]); // MOVEA.L #$ff0000,A0
    let read = [0x10f9, 0xa1, 0x0003]; // MOVE.B $a10003,(A0)+
    code.extend(read);
    for rise in 1..=4 {
        code.extend([0x13fc, 0, 0xa1, 0x0003]);
        code.extend(read);
        code.extend([0x13fc, 0x40, 0xa1, 0x0003]);
        code.extend(read);
        if timeout && rise == 3 {
            // Keep TH high across GX gamepad_refresh's 27th scanline tick.
            // 4 clocks/NOP, ~489 CPU clocks/line: sample at ~25 and ~28 lines.
            code.extend(std::iter::repeat_n(0x4e71, 3000));
            code.extend(read);
            code.extend(std::iter::repeat_n(0x4e71, 450));
            code.extend(read);
        }
    }
    // Let the counter reset between scans, then overwrite the same RAM log.
    code.extend(std::iter::repeat_n(0x4e71, 3500));
    code.push(0x6000); // BRA.W scan
    code.push((-2 * (code.len() - scan) as i16) as u16);
    rom.extend(code.into_iter().flat_map(u16::to_be_bytes));
    TestHost::load_with_options(Content::Bytes(&rom), &[(PAD, pad)]).unwrap()
}

#[test]
fn genesis_auto_follows_peripherals_and_startup_choices_override_it() {
    // GX gamepad_read: high CB/RLDU, low Start/A/00DU. Only six-button
    // devices substitute 0000, Mode/XYZ, 1111 on the third low through fourth low.
    let three = [0x6e, 0x22, 0x6e, 0x22, 0x6e, 0x22, 0x6e, 0x22, 0x6e];
    let six = [0x6e, 0x22, 0x6e, 0x22, 0x6e, 0x20, 0x6b, 0x2f, 0x6e];
    for (header, option, expected) in [
        ("J", "auto", three),
        ("J6", "auto", six),
        ("J6", "3-button", three),
        ("J", "6-button", six),
    ] {
        let mut host = genesis_probe(header.as_bytes(), option, false);
        let other = if expected == three {
            "6-button"
        } else {
            "3-button"
        };
        assert!(host.session().set_option(PAD, other).is_err());
        let ram = frame(&mut host, &[Button::Up, Button::B, Button::Y, Button::L]);
        assert_eq!(&ram[..9], &expected, "header={header}, pad={option}");
    }
}

#[test]
fn genesis_extra_buttons_change_only_the_extended_read() {
    // GX libretro.c maps RetroPad L/X/R/Select to Genesis X/Y/Z/Mode.
    for pad in ["3-button", "6-button"] {
        let mut host = genesis_probe(b"J", pad, false);
        let released = if pad == "6-button" {
            [0x7f, 0x33, 0x7f, 0x33, 0x7f, 0x30, 0x7f, 0x3f, 0x7f]
        } else {
            [0x7f, 0x33, 0x7f, 0x33, 0x7f, 0x33, 0x7f, 0x33, 0x7f]
        };
        assert_eq!(&frame(&mut host, &[])[..9], &released);
        for (button, mask) in [
            (Button::L, 4),
            (Button::X, 2),
            (Button::R, 1),
            (Button::Select, 8),
        ] {
            let mut pressed = released;
            if pad == "6-button" {
                pressed[6] &= !mask;
            }
            for _ in 0..2 {
                assert_eq!(
                    &frame(&mut host, &[button])[..9],
                    &pressed,
                    "{pad} {button:?}"
                );
            }
            assert_eq!(&frame(&mut host, &[])[..9], &released, "{pad} {button:?}");
        }
    }
}

#[test]
fn genesis_six_button_timeout_restores_directions_without_a_th_edge() {
    let mut host = genesis_probe(b"J6", "auto", true);
    let ram = frame(&mut host, &[Button::Right, Button::R]);
    // Third low, extended Z twice, ordinary Right, ordinary low and high.
    assert_eq!(&ram[5..11], &[0x30, 0x7e, 0x7e, 0x77, 0x33, 0x77]);
}

#[test]
fn only_loaded_genesis_offers_extra_pad_types() {
    for mut host in [
        z80_probe(4),
        z80_probe(6),
        TestHost::load(Content::None).unwrap(),
    ] {
        assert!(host.session().joypad_subclasses().is_empty());
        assert!(host.session().set_joypad_subclass(0, Some(0)).is_err());
    }
    let mut host = genesis_probe(b"J6", "auto", false);
    assert_eq!(
        host.session().joypad_subclasses(),
        ["MD Joypad 3 Button", "MD Joypad 6 Button"]
    );
    assert!(host.session().set_joypad_subclass(2, Some(0)).is_err());
    assert!(host.session().set_joypad_subclass(0, Some(2)).is_err());
}

#[test]
fn returning_to_retropad_uses_the_loaded_default() {
    for (header, option, default_six) in [
        ("J", "auto", false),
        ("J6", "auto", true),
        ("J6", "3-button", false),
        ("J", "6-button", true),
    ] {
        let mut host = genesis_probe(header.as_bytes(), option, false);
        for choice in [Some(0), None, Some(1), None] {
            host.session().set_joypad_subclass(0, choice).unwrap();
            let six = choice.map_or(default_six, |id| id == 1);
            assert_eq!(
                frame(&mut host, &[Button::L])[6],
                if six { 0x7b } else { 0x7f }
            );
        }
    }
}
