use super::*;
use retroflux_state::{State, decode, encode};

const ACTIVE: u64 = LINE * 70;
const FRAME: u64 = LINE * 262;

fn command(v: &mut Vdp, word: u16) {
    for byte in word.to_le_bytes() {
        v.write_control(byte);
    }
}

fn write(v: &mut Vdp, address: u16, bytes: &[u8]) {
    command(v, address);
    for &byte in bytes {
        v.write_data(byte);
    }
}

#[test]
fn graphics_two_uses_each_screen_thirds_pattern_and_color_rows() {
    let mut v = Vdp::new(Model::Sms);
    for reg in [0x8002, 0x8140, 0x820e, 0x83ff, 0x8403, 0x8576, 0x870f] {
        command(&mut v, reg);
    }
    write(&mut v, 0x7800 + 256, &[1]);
    write(&mut v, 0x4808, &[0x80]);
    write(&mut v, 0x6808, &[0x40]);
    v.render(64);
    assert_eq!(
        &v.pixels()[64 * 256..64 * 256 + 2],
        &[rgb565(0, 0, 5), rgb565(15, 15, 15)]
    );
}

#[test]
fn graphics_two_latches_sprite_color_and_early_clock() {
    let mut v = Vdp::new(Model::Sms);
    for reg in [0x8002, 0x8142, 0x820e, 0x83ff, 0x8403, 0x8576, 0x8603] {
        command(&mut v, reg);
    }
    write(&mut v, 0x7b00, &[0, 36, 3, 0x8f, 208]);
    write(&mut v, 0x5810, &[0x80]);
    v.parse_sprites(0);
    write(&mut v, 0x7b03, &[0]);
    v.render(1);
    assert_eq!(v.pixels()[256 + 12], rgb565(15, 15, 15));
}

#[test]
fn buffered_read_wrap_and_interrupted_command() {
    let mut v = Vdp::new(Model::Sms);
    write(&mut v, 0x7fff, &[0xba, 0xdc]);
    assert_eq!(v.read_data(), 0xdc);
    command(&mut v, 0x3fff);
    assert_eq!(v.read_data(), 0xba);
    assert_eq!(v.read_data(), 0xdc);
    v.write_control(3);
    v.read_status();
    command(&mut v, 0x3fff);
    assert_eq!(v.read_data(), 0xba);
}

#[test]
fn counters_and_interrupt_edges() {
    let mut v = Vdp::new(Model::Sms);
    assert_eq!(v.v_counter(), 192);
    assert_eq!(v.h_counter(), 0xf4);
    v.advance(230);
    assert_eq!(v.h_counter(), 0);
    v.advance(LINE - 1);
    assert_eq!(v.read_status(), 0x1f);
    v.advance(LINE);
    assert!(!v.irq());
    command(&mut v, 0x8120);
    assert!(v.irq());
    assert_eq!(v.read_status(), 0x9f);
    assert!(!v.irq());
    v.advance(26 * LINE);
    assert_eq!(v.v_counter(), 0xda);
    v.advance(27 * LINE);
    assert_eq!(v.v_counter(), 0xd5);
    write(&mut v, 0x7f00, &[208]); // end the sprite list before line 1
    command(&mut v, 0x8a01);
    v.advance(ACTIVE + LINE);
    assert_eq!(v.v_counter(), 1);
    assert!(!v.irq());
    v.advance(ACTIVE + LINE + 1);
    assert!(v.irq());
    v.advance(ACTIVE + LINE + 2);
    assert_eq!(v.read_status(), 0x1f);
    v.advance(ACTIVE + 2 * LINE + 1);
    assert!(!v.irq());
    v.advance(ACTIVE + 3 * LINE + 1);
    assert!(v.irq());
}

#[test]
fn gg_palette_pair_and_center_crop() {
    let mut v = Vdp::new(Model::Gear);
    command(&mut v, 0x8004);
    command(&mut v, 0x8140);
    write(&mut v, 0xc002, &[0x0f]);
    write(&mut v, 0x78cc, &[1, 0]); // name table column 6, row 3
    write(&mut v, 0x4020, &[0x80]);
    v.advance(ACTIVE + 23 * LINE);
    write(&mut v, 0xc003, &[0x0f]);
    v.advance(FRAME);
    assert_eq!(v.pixels().len(), 160 * 144);
    assert_eq!(v.pixels()[0], 0xf81f);
    assert!(v.pixels()[1..].iter().all(|&pixel| pixel == 0));
}

#[test]
fn sms_priority_collision_and_overflow() {
    let mut v = Vdp::new(Model::Sms);
    command(&mut v, 0x8004);
    command(&mut v, 0x8140);
    write(&mut v, 0xc001, &[3]);
    write(&mut v, 0xc011, &[12]);
    write(&mut v, 0x7800, &[1, 0x12]); // priority, horizontal flip
    write(&mut v, 0x4024, &[1]);
    write(&mut v, 0x6000, &[0xff]);
    write(&mut v, 0x7f00, &[0, 0, 0, 0, 0, 0, 0, 0, 0, 208]);
    v.advance(ACTIVE + LINE);
    assert_eq!(&v.pixels()[256..259], &[0xf800, 0x07e0, 0x07e0]);
    assert_eq!(v.read_status() & 0x60, 0x40);
    v.advance(ACTIVE + LINE + 335);
    assert_eq!(v.read_status() & 0x60, 0x20);
    assert_eq!(v.read_status(), 0x1f);
}

#[test]
fn state_restores_partial_frame_and_command() {
    let mut v = Vdp::new(Model::Sms);
    write(&mut v, 0xc010, &[0x30, 3]);
    v.advance(ACTIVE + LINE + 900);
    v.write_control(1);
    let mut bytes = vec![0; Vdp::SIZE];
    encode(&v, &mut bytes).unwrap();
    let mut restored: Vdp = decode(&bytes).unwrap();
    for v in [&mut v, &mut restored] {
        v.write_control(0x87);
        v.advance(FRAME);
        assert_eq!(v.pixels().len(), 256 * 192);
        assert_eq!(v.pixels()[511], 0x001f);
        assert_eq!(v.pixels()[512], 0xf800);
    }
    assert_eq!(v.pixels(), restored.pixels());
    bytes[9] = 0;
    assert!(decode::<Vdp>(&bytes).is_err());
}

#[test]
fn last_cpu_cycle_misses_scroll_latch_and_vertical_scroll_waits_for_next_frame() {
    let mut v = Vdp::new(Model::Sms);
    command(&mut v, 0x8004);
    command(&mut v, 0x8140);
    write(&mut v, 0xc001, &[0x3f]);
    write(&mut v, 0x7800, &[1, 0]);
    write(&mut v, 0x4020, &[0x80, 0, 0, 0, 0x80, 0, 0, 0, 0x80]);
    v.advance(ACTIVE - 15);
    command(&mut v, 0x8801);
    v.advance(ACTIVE);
    v.advance(ACTIVE + 1); // This instruction began after the latch.
    command(&mut v, 0x8908);
    v.advance(FRAME);
    assert_eq!(&v.pixels()[..2], &[0xffff, 0]);
    assert_eq!(&v.pixels()[256..258], &[0, 0xffff]);
    v.advance(FRAME * 2);
    assert_eq!(&v.pixels()[256..258], &[0, 0]);
}

#[test]
fn extended_height_is_applied_at_frame_boundary() {
    let mut v = Vdp::new(Model::Gear);
    command(&mut v, 0x8006);
    command(&mut v, 0x8110);
    assert_eq!(v.v_counter(), 192);
    v.advance(FRAME);
    assert_eq!(v.v_counter(), 224);
    v.advance(FRAME + 11 * LINE);
    assert_eq!(v.v_counter(), 0xe5);
    v.advance(FRAME + 38 * LINE);
    assert_eq!(v.v_counter(), 0);
    command(&mut v, 0x8108);
    v.advance(FRAME * 2);
    assert_eq!(v.v_counter(), 240);
    v.advance(FRAME * 2 + 22 * LINE);
    assert_eq!(v.v_counter(), 0);
}

#[test]
fn vram_transfer_crossing_line_zero_draws_before_vertical_scroll_latch() {
    let mut v = Vdp::new(Model::Sms);
    command(&mut v, 0x8004);
    command(&mut v, 0x8140);
    write(&mut v, 0xc001, &[3]);
    write(&mut v, 0x7800, &[1, 0]);
    write(&mut v, 0x4020, &[0x80, 0, 0, 0, 0x80]);
    command(&mut v, 0x8908);
    command(&mut v, 0x4020);
    v.advance(ACTIVE - 150);
    v.advance(ACTIVE + 90);
    v.write_data(0);
    v.advance(ACTIVE + LINE);
    assert_eq!(v.pixels()[0], 0xf800);
    assert_eq!(v.pixels()[256], 0);
}

#[test]
fn gg_cram_transfer_crossing_line_commits_before_pixel_mapping() {
    let mut v = Vdp::new(Model::Gear);
    command(&mut v, 0x8004);
    command(&mut v, 0x8140);
    let first = ACTIVE + 24 * LINE;
    write(&mut v, 0xc000, &[0]);
    v.advance(first - 210);
    v.advance(first + 30);
    v.write_data(1);
    v.advance(first + LINE);
    v.advance(first + LINE + 240);
    write(&mut v, 0xc000, &[0, 2]);
    v.advance(first + 2 * LINE);
    assert_eq!(v.pixels()[0], 2);
    assert_eq!(v.pixels()[160], 2);
    assert_eq!(v.pixels()[320], 4);
}

#[test]
fn hint_asserts_after_boundary_instruction_even_if_it_disables_line_interrupts() {
    let mut v = Vdp::new(Model::Sms);
    command(&mut v, 0x8a00);
    v.write_control(0x06);
    v.advance(ACTIVE);
    assert!(!v.irq());
    v.advance(ACTIVE + 11 * 15);
    v.write_control(0x80);
    v.advance(ACTIVE + 11 * 15);
    assert!(v.irq());
    v.read_status();
    assert!(!v.irq());
}

#[test]
fn hint_asserts_after_a_boundary_instruction_that_reads_status() {
    let mut v = Vdp::new(Model::Sms);
    command(&mut v, 0x8a00);
    v.advance(ACTIVE);
    v.advance(ACTIVE + 11 * 15);
    v.read_status();
    assert!(v.irq());
    v.advance(ACTIVE + 12 * 15);
    v.read_status();
    assert!(!v.irq());

    // Even if the line before asked too.
    v.advance(ACTIVE + LINE + 1);
    v.advance(ACTIVE + 2 * LINE);
    v.advance(ACTIVE + 2 * LINE + 11 * 15);
    v.read_status();
    assert!(v.irq());
}

#[test]
fn text_and_multicolor_draw_from_the_first_kilobyte_tables() {
    let mut v = Vdp::new(Model::Sg);
    for reg in [0x8000, 0x81d0, 0x8201, 0x8400, 0x87f4] {
        command(&mut v, reg);
    }
    write(&mut v, 0x4400, &[1]);
    write(&mut v, 0x4008, &[0x80]);
    v.render(0);
    // Text starts 8 pixels in: colour 15 on 4.
    let row = &v.pixels()[..10];
    assert_ne!(row[8], row[9]);
    assert_eq!(row[0], row[9]);

    command(&mut v, 0x81c8);
    write(&mut v, 0x4008, &[0xf4]);
    v.render(0);
    let row = &v.pixels()[..8];
    assert_eq!(row[..4], [row[0]; 4]);
    assert_eq!(row[4..], [row[4]; 4]);
    assert_ne!(row[0], row[4]);
}

#[test]
fn first_model_masks_tables_that_the_second_ignores() {
    // Tile 1 with table register 3 clearing its low planes' index bits.
    let pixel = |model| {
        let mut v = Vdp::new(model);
        for reg in [0x8004, 0x8140, 0x82ff, 0x8300, 0x84ff] {
            command(&mut v, reg);
        }
        v.palette[1] = 0x1234;
        write(&mut v, 0x7800, &[2, 0]);
        write(&mut v, 0x4040, &[0x80, 0, 0, 0]);
        v.render(0);
        v.pixels()[0]
    };
    assert_eq!(pixel(Model::SmsTwo), 0x1234);
    assert_eq!(pixel(Model::Sms), 0);
}

#[test]
fn only_later_models_show_taller_pictures() {
    for (model, lines) in [
        (Model::Sms, 192),
        (Model::SmsTwo, 224),
        (Model::GearSms, 224),
    ] {
        let mut v = Vdp::new(model);
        command(&mut v, 0x8006);
        command(&mut v, 0x8150);
        v.advance(FRAME + LINE);
        // The settled height belongs to the next picture, not the last one.
        assert_eq!(v.pixels().len(), 256 * 192);
        v.advance(FRAME + ACTIVE);
        assert_eq!(v.pixels().len(), 256 * lines);
    }
}

#[test]
fn a_held_picture_ignores_transfers_that_cross_a_line() {
    // A palette write redraws its line, and a pattern write line zero.
    for (line, target) in [(0, 0x4020), (51, 0xc000)] {
        let mut v = Vdp::new(Model::Sms);
        command(&mut v, 0x8004);
        command(&mut v, 0x8140);
        write(&mut v, 0xc001, &[3]);
        write(&mut v, 0x7800, &[1, 0]);
        write(&mut v, 0x4020, &[0x80, 0, 0, 0, 0x80]);
        command(&mut v, 0x8908);
        command(&mut v, target);
        v.advance(ACTIVE + line * LINE - 150);
        v.hold = true;
        let held = v.pixels().to_vec();
        v.advance(ACTIVE + line * LINE + 90);
        v.write_data(0x3f);
        assert!(v.pixels() == held, "line {line}");
    }
}

#[test]
fn a_mode_change_during_a_line_boundary_applies_to_the_new_line() {
    // The first register hides the left column or leaves Mode 4.
    for (value, pixel) in [(0x24, 0), (0x00, 8)] {
        for (crosses, start) in [
            (true, ACTIVE + 40 * LINE - 150),
            (false, ACTIVE + 40 * LINE),
        ] {
            let mut v = Vdp::new(Model::SmsTwo);
            command(&mut v, 0x8004);
            command(&mut v, 0x8140);
            write(&mut v, 0xc000, &[0, 3]);
            write(&mut v, 0x4000, &[0xff, 0, 0, 0].repeat(8));
            v.advance(start);
            v.write_control(value);
            v.advance(ACTIVE + 40 * LINE + 15);
            v.write_control(0x80);
            assert_eq!(v.pixels()[39 * 256 + pixel], 0xf800);
            assert_eq!(
                v.pixels()[40 * 256 + pixel] != 0xf800,
                crosses,
                "{value:#x}"
            );
        }
    }
}

#[test]
fn a_european_picture_has_more_lines_around_it() {
    let mut v = Vdp::new(Model::Sms);
    v.timing = Timing::new(crate::region::Region::Europe, None);
    // Time starts at the bottom of the picture.
    for (line, count) in [(191 + 51, 0xf2), (191 + 52, 0xba), (312, 0xff), (313, 0)] {
        v.advance((line - 192) * LINE);
        assert_eq!(v.v_counter(), count, "line {line}");
    }
}

/// A converter showing a white backdrop.
fn converter() -> Vdp {
    let mut v = Vdp::new(Model::Converter);
    for reg in [0x8004, 0x8140, 0x85ff, 0x8700] {
        command(&mut v, reg);
    }
    write(&mut v, 0xc010, &[0x3f]);
    command(&mut v, 0x5000);
    v
}

const WHITE: u16 = 0xffff;

#[test]
fn the_converter_draws_nothing_before_mode_4() {
    let mut v = converter();
    v.advance(ACTIVE);
    assert_eq!(v.pixels()[0], 0); // Color 0 of the blank tiles.
    command(&mut v, 0x8100);
    v.advance(ACTIVE + LINE);
    assert_eq!(v.pixels()[256], WHITE);
    command(&mut v, 0x8000);
    v.advance(ACTIVE + 2 * LINE);
    assert_eq!(v.pixels()[512], 0);
    command(&mut v, 0x8004);
    v.advance(ACTIVE + 3 * LINE);
    assert_eq!(v.pixels()[768], WHITE);
}

#[test]
fn the_converter_switches_its_display_in_the_middle_of_a_line() {
    let mut v = converter();
    v.advance(ACTIVE + 860 + 840);
    command(&mut v, 0x8100);
    assert_eq!(v.pixels()[99..101], [0, WHITE]);
    v.advance(ACTIVE + LINE + 860 + 840);
    command(&mut v, 0x8140);
    assert_eq!(v.pixels()[256 + 99..256 + 101], [WHITE, 0]);
}

#[test]
fn converter_writes_beat_the_line_that_starts_during_them() {
    let mut v = converter();
    v.advance(ACTIVE - 5);
    v.write_converter(ACTIVE - 5, true, 0);
    v.write_converter(ACTIVE + 5, true, 0x81);
    assert_eq!(v.pixels()[0], WHITE);
    // Except for the horizontal scroll, which that line has already taken.
    v.advance(ACTIVE + LINE - 5);
    v.write_converter(ACTIVE + LINE - 5, true, 7);
    v.write_converter(ACTIVE + LINE + 5, true, 0x88);
    assert_eq!([v.now, u64::from(v.hscroll)], [ACTIVE + LINE + 5, 7]);
    assert_eq!(v.reg[8], 7);
}

#[test]
fn converter_status_tells_where_the_beam_is() {
    let mut v = converter();
    let mut status = |at| {
        v.advance(at);
        v.read_status() & 0x1f
    };
    assert_eq!(status(LINE / 2), 8);
    assert_eq!(status(LINE), 8 | 4);
    assert_eq!(status(ACTIVE - LINE - 5), 8);
    // The flag drops a line before the picture, once that line is under way.
    assert_eq!(status(ACTIVE - LINE), 8 | 4);
    assert_eq!(status(ACTIVE - LINE + 600), 0);
    assert_eq!(status(ACTIVE + 600), 0);
}

#[test]
fn converter_commands_keep_the_address_until_they_are_whole() {
    let mut v = converter();
    write(&mut v, 0x4123, &[1, 2, 3]);
    command(&mut v, 0x0123);
    v.write_control(0xff);
    // Reading data ends the command.
    assert_eq!([v.read_data(), v.read_data()], [1, 2]);
    // A write leaves the byte that was read ahead.
    v.write_data(9);
    assert_eq!(v.read_data(), 3);
}

/// Write a register in an instruction that ends just after `line` starts.
fn write_across(v: &mut Vdp, line: u64, word: u16) {
    let [value, command] = word.to_le_bytes();
    v.advance(line - 150);
    v.write_control(value);
    v.advance(line + 15);
    v.write_control(command);
}

/// A picture whose first row of tiles is red and the rest black, with white
/// for sprites.
fn striped() -> Vdp {
    let mut v = Vdp::new(Model::SmsTwo);
    for word in [0x8004, 0x8140, 0x82ff, 0x85ff, 0x86fb, 0x8a40] {
        command(&mut v, word);
    }
    write(&mut v, 0xc001, &[3]);
    write(&mut v, 0xc011, &[0x3f]);
    write(&mut v, 0x7800, &[1, 0].repeat(32));
    write(&mut v, 0x4020, &[0xff, 0, 0, 0].repeat(8));
    write(&mut v, 0x4060, &[0xff, 0, 0, 0].repeat(8));
    v
}

#[test]
fn a_vertical_scroll_written_as_the_picture_starts_applies_to_it() {
    let mut v = striped();
    write_across(&mut v, ACTIVE, 0x8908);
    v.advance(ACTIVE + 2 * LINE);
    assert_eq!([v.pixels()[0], v.pixels()[256]], [0; 2]);
}

#[test]
fn a_sprite_table_moved_before_the_first_line_is_used_for_it() {
    let mut v = striped();
    // Only the table at $3e00 has a sprite on the first line.
    write(&mut v, 0x7f00, &[208]);
    write(&mut v, 0x7e00, &[255, 208]);
    write(&mut v, 0x7e80, &[0, 3]);
    let mut moved = striped();
    moved.vram = v.vram.clone();
    write_across(&mut moved, ACTIVE - LINE, 0x85fd);
    v.advance(ACTIVE + LINE);
    moved.advance(ACTIVE + LINE);
    assert_eq!(v.pixels()[0], 0xf800);
    assert_eq!(moved.pixels()[0], 0xffff);
}

#[test]
fn sprite_settings_written_as_a_line_starts_apply_to_it() {
    // Blank sprite tiles, then a shift to the left, which hides column 1.
    for word in [0x86ff, 0x800c] {
        let mut v = striped();
        write(&mut v, 0x7f00, &[39, 208]);
        write(&mut v, 0x7f80, &[1, 3]);
        write(&mut v, 0x4060, &[0x80, 0, 0, 0].repeat(8));
        write_across(&mut v, ACTIVE + 40 * LINE, word);
        // The sprite is on the eight lines from the 40th.
        assert_eq!(v.pixels()[40 * 256 + 1], 0, "{word:#x}");
        write_across(&mut v, ACTIVE + 41 * LINE, 0x8004);
        write_across(&mut v, ACTIVE + 42 * LINE, 0x86fb);
        assert_eq!(v.pixels()[42 * 256 + 1], 0xffff, "{word:#x}");
    }
}

#[test]
fn text_colors_written_as_a_line_starts_apply_to_it() {
    let mut v = Vdp::new(Model::Sms);
    for word in [0x8000, 0x8150, 0x820e, 0x8400, 0x871f] {
        command(&mut v, word);
    }
    write_across(&mut v, ACTIVE + 40 * LINE, 0x8714);
    let mut written_before = Vdp::new(Model::Sms);
    written_before.reg = v.reg;
    written_before.advance(ACTIVE + 41 * LINE);
    let row = 40 * 256..41 * 256;
    assert_ne!(v.pixels()[39 * 256 + 20], v.pixels()[40 * 256 + 20]);
    assert_eq!(v.pixels()[row.clone()], written_before.pixels()[row]);
}

#[test]
fn reading_the_status_leaves_the_number_of_the_sprite_that_ended_the_search() {
    let mut v = Vdp::new(Model::Sg);
    for word in [0x8000, 0x81c0, 0x8576] {
        command(&mut v, word);
    }
    write(&mut v, 0x7b00, &[100, 0, 0, 0, 100, 0, 0, 0, 208]);
    v.advance(ACTIVE + 10 * LINE);
    assert_eq!(v.read_status(), 0x82);
    assert_eq!(v.read_status(), 2);
}

#[test]
fn the_second_master_system_ignores_low_address_bits_in_the_older_modes() {
    // With these tables, the first model draws every third of the picture
    // from the first third's patterns and colors.
    let pixel = |model| {
        let mut v = Vdp::new(model);
        for word in [0x8002, 0x8140, 0x820e, 0x839f, 0x8400, 0x8576, 0x8700] {
            command(&mut v, word);
        }
        write(&mut v, 0x4800, &[0x80]);
        write(&mut v, 0x6800, &[0xf0]);
        write(&mut v, 0x7b00, &[208]);
        v.render(64);
        v.pixels()[64 * 256]
    };
    assert_eq!(pixel(Model::SmsTwo), 0xffff);
    assert_ne!(pixel(Model::Sms), 0xffff);
}
