use super::Vdp;
use crate::{
    mode5::{
        LINE,
        tests::{checkpoint, put, setup},
    },
    timing::FRAME,
};

// Look up one nibble at a time, independent of the packed row layout.
fn pixel(v: &Vdp, attr: u16, y: usize, x: usize) -> u8 {
    let height = v.tile_height();
    let row = if attr & 0x1000 == 0 {
        y % height
    } else {
        height - 1 - y % height
    };
    let column = if attr & 0x800 == 0 { x } else { 7 - x };
    let address = (usize::from(attr & 2047) * height + row) * 4 + column / 2;
    let byte = v.byte(address);
    let color = if column & 1 == 0 {
        byte >> 4
    } else {
        byte & 15
    };
    color | ((attr >> 9) as u8 & 0x70)
}

fn check_row(v: &Vdp, attr: u16, row: usize) {
    assert_eq!(
        v.tile(attr, row),
        std::array::from_fn(|x| pixel(v, attr, row, x)),
        "{attr:04x} row {row}"
    );
}

// Independent per-pixel scroll and window addressing for both planes.
fn plane_pixel(v: &Vdp, plane: usize, y: u16, x: usize) -> u8 {
    let line = v.field_y(y);
    let height = v.tile_height();
    let (left, right) = if plane == 0 { v.window(y) } else { (0, 0) };
    if (left..right).contains(&x) {
        let stride = if v.wide() { 64 } else { 32 };
        let index = line / height * stride + x / 8; // Window table at zero.
        return pixel(v, v.vram.words()[index], line, x % 8);
    }
    let scroll = usize::from(v.vram.words()[0x7e00 + plane]);
    let fine = scroll % 16;
    let start = if left == 0 { right } else { 0 };
    let partial = x < start + fine;
    let dy = if v.reg[11] & 4 == 0 {
        v.vsram[plane]
    } else if partial {
        if v.wide() {
            v.vsram[38] & v.vsram[39]
        } else {
            0
        }
    } else {
        v.vsram[2 * ((x - fine) / 16) + plane]
    };
    let sx = (x + 65536 - scroll) + usize::from(partial && start != 0) * 16;
    let sy = (line + usize::from(dy)) & ((32 * (1 + (v.reg[16] as usize >> 4)) * height) - 1);
    let (stride, width) = [(32, 32), (64, 64), (0, 32), (128, 128)][v.reg[16] as usize & 3];
    let row = if stride == 0 {
        (sy / height / 64) * 32
    } else {
        (sy / height * stride) % 4096
    };
    let index = [0x2000, 0x4000][plane] + row + sx / 8 % width;
    pixel(v, v.vram.words()[index], sy, sx % 8)
}

#[test]
fn fine_scroll_matches_scalar_pixels_across_window_and_column_boundaries() {
    let mut v = setup();
    let mut seed = 1u32;
    for i in 0..32768 {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        v.store_vram(i, (seed >> 16) as u16);
    }
    v.reg[2] = 0x10;
    v.reg[4] = 4;
    v.reg[13] = 63;
    v.vsram = std::array::from_fn(|i| (i * 61 + 27) as u16);
    for mode in 0..8 {
        v.reg[12] = mode & 1;
        v.cols = if mode & 1 == 0 { 256 } else { 320 };
        v.interlace = if mode & 2 == 0 { 0 } else { 6 };
        v.reg[11] = mode & 4;
        for fine in 0..16 {
            v.reg[16] = (fine & 3) | ((fine >> 2) << 4);
            v.odd = fine & 1 == 0;
            for plane in 0..2 {
                v.store_vram(0x7e00 + plane, 0x370 + u16::from(fine));
                for window in [0, 1, 15, 20, 0x80, 0x83, 0x8f] {
                    v.reg[17] = window;
                    let y = u16::from(fine) * 13 + 16;
                    let mut actual = [0; 320];
                    v.plane(y, plane, &mut actual);
                    for (x, &p) in actual[..usize::from(v.cols)].iter().enumerate() {
                        assert_eq!(
                            p,
                            plane_pixel(&v, plane, y, x),
                            "mode {mode} plane {plane} window {window} fine {fine} x {x}"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn every_pattern_word_flip_and_palette_matches_live_vram() {
    let mut v = setup();
    for word in 0..=u16::MAX {
        let index = usize::from(word & 32767);
        v.store_vram(index, word.wrapping_mul(40503));
        v.interlace = if word & 0x8000 == 0 { 0 } else { 6 };
        let tile = (index / 2 / v.tile_height()) as u16;
        let row = index / 2 % v.tile_height();
        let palette = (word & 7) << 13;
        check_row(&v, tile | palette, row);
        check_row(&v, tile | palette | 0x1800, v.tile_height() - 1 - row);
    }
}

#[cfg(feature = "profile")]
#[test]
fn reuse_is_physical_and_stops_at_a_changed_word_or_frame_drain() {
    use crate::profile::{self, Family};
    let mut v = setup();
    profile::reset();
    profile::select(Family::Genesis);
    v.tile(0, 0);
    v.tile(0xf800, 7); // Both flips, different attributes, same physical row.
    v.store_vram(0, 0);
    v.tile(0, 0);
    v.store_vram(1, 0x0123);
    v.tile(0, 0);
    let counts: std::collections::BTreeMap<_, _> = profile::take().into_iter().collect();
    assert_eq!(counts["video.tile_rows"], 4);
    assert_eq!(counts["video.row_reuse"], 2);
    assert_eq!(counts["video.vram_changes"], 1);
    profile::select(Family::Genesis);
    v.tile(0, 0);
    assert!(profile::take().contains(&("video.row_reuse", 0)));
}

#[test]
fn pattern_reads_follow_odd_writes_dma_remapping_and_restore() {
    let mut v = setup();
    put(&mut v, 1, 1, &[0x0123, 0x4567]);
    check_row(&v, 0, 0);
    v.write_control(0x8f01);
    v.write_control(0x9305);
    v.write_control(0x9780);
    put(&mut v, 33, 1, &[0xabcd]);
    v.advance(super::LINE);
    check_row(&v, 0, 0);
    v.write_control(0x8110);
    v.write_data(0x9abc);
    v.write_control(0x8114);
    let restored = checkpoint(&v);
    for name in 0..512 {
        for row in 0..8 {
            check_row(&v, name, row);
            check_row(&restored, name, row);
            assert_eq!(v.tile(name, row), restored.tile(name, row));
        }
    }
}

#[test]
fn late_display_enable_preprocesses_half_the_sprites_of_the_next_line() {
    // Raster line 70 of the picture is frame line 108; 860 ends HBLANK.
    let line = (262 - 224 + 70) * LINE;
    for (phase, visible) in [(300, true), (400, false)] {
        let mut v = setup();
        v.write_control(0x8c81);
        v.write_control(0x8570); // sprite table at $e000
        put(&mut v, 3, 2, &[0xeee]);
        put(&mut v, 1, 32, &[0x1111; 16]);
        // Link 41 sprites; only the last one crosses lines 71 and 72.
        for i in 0..41_u16 {
            let y = if i == 40 { 128 + 71 } else { 0 };
            put(&mut v, 1, 0xe000 + i * 8, &[y, (i + 1) % 41, 1, 128]);
        }
        v.advance(FRAME + line + phase);
        v.write_control(0x8154);
        v.advance(FRAME + line + 3 * LINE);
        let row = |y: usize| v.pixels()[y * 320] != 0;
        assert_eq!((row(71), row(72)), (visible, true), "phase {phase}");
    }
}

#[test]
fn a_kept_palette_follows_everything_that_colors_depend_on() {
    let mut cram = std::array::from_fn(|i| (i as u16 * 0x222) & 0xeee);
    let mut kept = super::Palette::default();
    let mut check = |cram: &[u16; 64], mode| {
        let mut fresh = super::Palette::default();
        fresh.update(cram, mode);
        kept.update(cram, mode);
        assert_eq!(kept.colors, fresh.colors);
        fresh.colors
    };
    let modes = [[4, 0, 0], [0, 0, 0], [4, 5, 0], [4, 5, 8]];
    let seen = modes.map(|mode| check(&cram, mode));
    assert!(seen.windows(2).all(|pair| pair[0] != pair[1]));
    cram[9] ^= 0x0e0;
    assert_ne!(check(&cram, modes[3]), seen[3]);
}

#[test]
fn a_kept_sprite_list_follows_the_table_and_the_mode() {
    let mut v = Vdp::default();
    v.reg[5] = 0x40;
    v.cols = 320;
    let base = v.sat_base();
    for sprite in 0..80 {
        v.store_vram(base + 4 * sprite + 1, sprite as u16 + 1);
    }
    let mut seen = std::collections::HashSet::new();
    let mut random = 1u32;
    for change in 0..400 {
        random = random.wrapping_mul(0x0019_660d).wrapping_add(0x3c6e_f35f);
        let (sprite, value) = ((random >> 8) as usize % 80, (random >> 16) as u16);
        // Links mostly go on to the next sprite, but can end or repeat.
        let link = if value & 0x700 == 0 {
            value & 127
        } else {
            sprite as u16 + 1
        };
        v.store_vram(base + 4 * sprite, 128 + value % 240);
        v.store_vram(base + 4 * sprite + 1, (value & 0xf00) | link);
        v.interlace = if change % 50 < 40 { 0 } else { 6 };
        v.cols = if change % 70 < 60 { 320 } else { 256 };
        for y in (0..224).step_by(9) {
            let parse = |v: &mut Vdp| {
                v.flags = 0;
                v.parse_sprites(y, 320);
                let bank = y as usize & 1;
                let count = v.sprite_count[bank] as usize;
                (v.sprites[bank][..count].to_vec(), v.flags)
            };
            let kept = parse(&mut v);
            v.sprite_list = Default::default();
            assert_eq!(kept, parse(&mut v));
            seen.insert(kept.0);
        }
    }
    assert!(seen.len() > 300, "{} different lines", seen.len());
}

/// Draw a line with only an opaque sprite, 32 pixels wide.
fn draw_sprite(v: &mut Vdp, y: u16, x: u16) -> bool {
    let bank = usize::from(y & 1);
    v.sprites[bank][0] = [1, x, 0, 12];
    v.sprite_count[bank] = 1;
    v.flags = 0;
    v.render(y, v.cols);
    v.flags & 32 != 0
}

fn sprites_only() -> Vdp {
    let mut v = setup();
    v.reg[1] = 0x44;
    v.reg[5] = 0x40;
    v.reg[13] = 0x20;
    v.rows = 224;
    v.cols = 320;
    v.reg[12] = 0x81;
    for word in 16..80 {
        v.store_vram(word, 0x1111);
    }
    v
}

#[test]
fn a_sprite_collides_with_an_earlier_line_only_past_the_edges() {
    for (x, collides) in [
        (128, false),
        (120, true),
        (128 + 312, true),
        (97, true), // One pixel on screen, as far left as sprites are drawn.
        (96, false),
    ] {
        let mut v = sprites_only();
        assert!(!draw_sprite(&mut v, 10, x));
        assert_eq!(draw_sprite(&mut v, 11, x), collides, "sprite at {x}");
    }
}

#[test]
fn a_scrolled_plane_clears_what_it_covers_past_the_edges() {
    let mut v = sprites_only();
    // Eight pixels past the left edge, which plane B's scroll by 8 covers.
    assert!(!draw_sprite(&mut v, 10, 120));
    v.store_vram(0x4001, 8);
    assert!(!draw_sprite(&mut v, 11, 120));
    v.store_vram(0x4001, 9);
    assert!(draw_sprite(&mut v, 12, 120));
}

#[test]
fn the_end_of_a_wide_line_is_past_the_edge_of_a_narrow_one() {
    let mut v = sprites_only();
    assert!(!draw_sprite(&mut v, 10, 128 + 256));
    v.cols = 256;
    v.reg[12] = 0;
    assert!(draw_sprite(&mut v, 11, 128 + 248));
}

#[test]
fn a_snapshot_keeps_what_is_past_the_edges() {
    let mut v = sprites_only();
    assert!(!draw_sprite(&mut v, 10, 120));
    let mut restored = checkpoint(&v);
    assert!(draw_sprite(&mut restored, 11, 120));
}
