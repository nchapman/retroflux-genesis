use super::{LINE, Vdp};
use crate::timing::FRAME;
use retroflux_state::{State, decode, encode};

pub(super) fn setup() -> Vdp {
    let mut v = Vdp::default();
    for command in [0x8004, 0x8114, 0x8f02] {
        v.write_control(command);
    }
    v
}
fn command(v: &mut Vdp, code: u16, addr: u16) {
    v.write_control((code << 14) | (addr & 0x3fff));
    v.write_control(((code & 0x3c) << 2) | (addr >> 14));
}
pub(super) fn put(v: &mut Vdp, code: u16, addr: u16, words: &[u16]) {
    command(v, code, addr);
    for &word in words {
        v.write_data(word);
    }
}
pub(super) fn checkpoint(v: &Vdp) -> Vdp {
    let mut bytes = vec![0; Vdp::SIZE];
    encode(v, &mut bytes).unwrap();
    decode(&bytes).unwrap()
}

#[test]
fn cold_start_and_interrupt_priority() {
    let mut v = setup();
    v.write_control(0x8174);
    v.write_control(0x8014);
    v.write_control(0x8a00);
    v.advance(770);
    assert_eq!(v.irq(), 0);
    assert_eq!(v.read_status() & 12, 12);
    v.advance(69 * LINE);
    assert_eq!(v.read_status() & 8, 0);
    assert_eq!(v.hv(v.time()), 0xff85);
    v.advance(70 * LINE);
    assert_eq!(v.irq(), 4);
    v.advance(FRAME + 769);
    assert_eq!(v.height(), 192);
    assert_eq!(v.irq(), 4);
    v.advance(FRAME + 770);
    assert_eq!(v.read_status() & 128, 128);
    assert_eq!(v.irq(), 6);
    v.acknowledge();
    assert_eq!(v.irq(), 4);
    v.acknowledge();
    assert_eq!(v.irq(), 0);
    v.advance(FRAME * 2);
    assert_eq!(v.height(), 224);
}

#[test]
fn hint_masked_after_sampling_is_still_acknowledged() {
    let mut v = setup();
    v.write_control(0x8014);
    v.write_control(0x8a00);
    v.advance(70 * LINE);
    assert_eq!(v.irq(), 4);
    v.write_control(0x8004);
    v.acknowledge();
    v.write_control(0x8014);
    assert_eq!(v.irq(), 0);
}

#[test]
fn a_fill_waiting_for_data_is_busy_only_until_the_next_frame() {
    let mut v = setup();
    v.write_control(0x8114);
    for command in [0x9302, 0x9400, 0x9780] {
        v.write_control(command);
    }
    v.advance(FRAME - LINE);
    command(&mut v, 0x21, 0);
    assert_eq!(v.read_status() & 2, 2);
    v.advance(FRAME);
    assert_eq!(v.read_status() & 2, 0);
    v.write_data(0x1234);
    assert_eq!(v.read_status() & 2, 2);
}

#[test]
fn a_width_change_on_the_vblank_line_does_not_move_that_frames_interrupt() {
    for (mode, at, vint) in [(0x81, 779, 788), (0, 760, 770)] {
        let mut v = setup();
        v.write_control(0x8c00 | mode);
        v.write_control(0x8134);
        v.advance(FRAME + at);
        v.write_control(0x8c00 | (mode ^ 0x81));
        v.advance(FRAME + vint - 1);
        assert_eq!(v.irq(), 0);
        v.advance(FRAME + vint);
        assert_eq!(v.irq(), 6);
        v.acknowledge();
        // The next frame uses the new width.
        v.advance(2 * FRAME + 1558 - vint - 1);
        assert_eq!(v.irq(), 0);
        v.advance(2 * FRAME + 1558 - vint);
        assert_eq!(v.irq(), 6);
    }
}

#[test]
fn a_gun_hit_freezes_the_counter_for_one_line_and_interrupts() {
    let mut v = setup();
    v.write_control(0x8b08); // external interrupt enabled
    v.advance(FRAME + 48 * LINE);
    let running = v.hv(v.time());
    v.track_gun(Some((11, 0)), true); // another line
    v.track_gun(Some((10, 0)), false); // HL input disabled
    assert_eq!((v.irq(), v.hv(v.time())), (0, running));
    v.track_gun(Some((10, 0x94)), true);
    assert_eq!((v.irq(), v.hv(v.time())), (2, 0x0ae9));
    assert!(checkpoint(&v).valid());
    v.advance(FRAME + 49 * LINE);
    let hit = v.hv(v.time());
    v.track_gun(None, true);
    assert_eq!(hit, 0x0ae9);
    assert_ne!(v.hv(v.time()), hit);
    v.acknowledge();
    assert_eq!(v.irq(), 0);
}

#[test]
fn h40_counter_sync_latch_and_vint_edge() {
    let mut v = setup();
    v.write_control(0x8c81);
    v.write_control(0x8124);
    v.advance(FRAME + 279);
    assert_eq!(v.hv(v.time()), 0xe0b6);
    v.advance(FRAME + 280);
    v.write_control(0x8006);
    v.advance(FRAME + 787);
    assert_eq!(v.hv(v.time()), 0xe0e4);
    assert_eq!(v.irq(), 0);
    v.write_control(0x8004);
    assert_eq!(v.hv(v.time()), 0xe000);
    v.advance(FRAME + 788);
    assert_eq!(v.irq(), 6);
}

#[test]
fn partial_commands_odd_vram_and_open_bus() {
    let mut v = setup();
    v.write_control(0x7fff);
    let mut v = checkpoint(&v);
    v.write_control(3);
    v.write_data(0x1234);
    v.write_data(0x5678);
    command(&mut v, 0, 0xfffe);
    assert_eq!(v.read_data(), 0x3412);
    assert_eq!(v.read_data(), 0x7856);
    put(&mut v, 5, 0, &[0xffff]);
    put(&mut v, 3, 2, &[0xffff]);
    command(&mut v, 4, 80);
    assert_eq!(v.read_data(), 0x17ff);
    command(&mut v, 8, 2);
    assert_eq!(v.read_data(), 0x1efe);
    v.write_control(0x4000);
    v.read_status();
    command(&mut v, 0, 0);
    assert_eq!(v.read_data(), 0x7856);
}

#[test]
fn fifo_full_stalls_until_first_word_slot() {
    let mut v = setup();
    v.write_control(0x8154);
    v.advance(70 * LINE);
    put(&mut v, 1, 0, &[1, 2, 3, 4]);
    assert_eq!(v.read_status() & 0x300, 0x100);
    v.write_data(5);
    assert_eq!(v.stall(), 511);
    assert_eq!(v.stall(), 0);
    v.advance(71 * LINE);
    assert_eq!(v.read_status() & 0x300, 0x200);
}

#[test]
fn rewinding_stays_on_the_line_and_after_its_interrupt() {
    let mut vdp = Vdp::default();
    let line = FRAME + 10 * LINE;
    vdp.advance(line + 900);

    vdp.rewind(line + 500);
    assert_eq!(vdp.now, line + 500);
    vdp.rewind(line - 1);
    assert_eq!(vdp.now, line);

    let vint = FRAME + vdp.vint_delay();
    vdp = Vdp::default();
    vdp.advance(vint + 50);
    vdp.rewind(vint - 50);
    assert_eq!(vdp.now, vint);
}

#[test]
fn external_dma_wraps_in_source_bank_and_resumes_on_next_line() {
    let mut v = setup();
    v.write_control(0x8154);
    v.advance(70 * LINE);
    for command in [0x930a, 0x95ff, 0x96ff, 0x977f] {
        v.write_control(command);
    }
    command(&mut v, 33, 0);
    assert_eq!(v.dma_address(), Some(0xfffffe));
    v.dma_word(1);
    let mut v = checkpoint(&v);
    for i in 2..=10 {
        assert_eq!(v.dma_address(), Some(0xfe0000 + (i - 2) * 2));
        v.dma_word(i as u16);
    }
    assert_eq!(v.dma_address(), None);
    assert_eq!(v.stall(), LINE + 855);
    assert_eq!(&v.vram.words()[7..10], &[8, 0, 0]);
    let mut v = checkpoint(&v);
    v.advance(71 * LINE);
    assert_eq!(&v.vram.words()[7..10], &[8, 9, 10]);
    assert_eq!(&v.reg[19..23], &[0, 0, 9, 0]);
}

#[test]
fn fill_seed_copy_and_busy_deadline() {
    let mut v = setup();
    for command in [0x8f01, 0x9303, 0x9780] {
        v.write_control(command);
    }
    command(&mut v, 33, 0);
    assert_eq!(v.read_status() & 2, 2);
    v.write_data(0xabcd);
    assert_eq!(&v.vram.words()[..2], &[0xabcd, 0xabab]);
    v.advance(100);
    assert_eq!(v.read_status() & 2, 2);
    v.advance(101);
    assert_eq!(v.read_status() & 2, 0);
    for command in [0x9304, 0x9500, 0x97c0] {
        v.write_control(command);
    }
    command(&mut v, 49, 16);
    assert_eq!(&v.vram.words()[8..10], &[0xabcd, 0xabab]);
    assert_eq!(v.stall(), 0);
}

#[test]
fn planes_window_and_sprite_priority_remap_to_rgb565() {
    let mut v = setup();
    for command in [0x8230, 0x8328, 0x8407, 0x8570, 0x8c81, 0x8d3f, 0x9101] {
        v.write_control(command);
    }
    put(&mut v, 3, 0, &[0, 14, 224, 3584]);
    put(&mut v, 1, 32, &[0x1111; 16]);
    put(&mut v, 1, 64, &[0x2222; 16]);
    put(&mut v, 1, 96, &[0x3333; 16]);
    put(&mut v, 1, 0xa000, &[1, 1]);
    put(&mut v, 1, 0xc004, &[1, 1]);
    put(&mut v, 1, 0xe004, &[0x8002, 2]);
    put(&mut v, 1, 0xe000, &[0, 0]);
    // Separate SAT from plane B, then overlap two sprites.
    v.write_control(0x8578);
    put(&mut v, 1, 0xf000, &[128, 1, 3, 132, 128, 0, 2, 132]);
    v.write_control(0x8154);
    v.advance(FRAME);
    assert_eq!(v.read_status() & 32, 32);
    assert_eq!(v.read_status() & 32, 0);
    assert_eq!(v.pixels().len(), 320 * 192);
    let row = &v.pixels()[..32];
    assert_eq!(&row[..4], &[0xe800; 4]);
    assert_eq!(&row[4..12], &[29; 8]);
    assert_eq!(&row[16..24], &[0x760; 8]);
    assert_eq!(&row[24..], &[0xe800; 8]);
}

#[test]
fn narrowing_mid_frame_confines_plane_a_but_not_plane_b_to_the_new_width() {
    let mut v = setup();
    for command in [0x8230, 0x8407, 0x8578, 0x8c81, 0x8d3f, 0x8154] {
        v.write_control(command);
    }
    put(&mut v, 3, 0, &[0, 14, 224]);
    put(&mut v, 1, 0, &[0x1111; 16]); // plane A's tile
    put(&mut v, 1, 32, &[0x2222; 16]); // plane B's
    put(&mut v, 1, 0xe000, &[1; 128]);
    put(&mut v, 1, 0xfc00, &[3]); // plane A scrolls three pixels right
    v.advance(FRAME + 43 * LINE + 1000);
    v.write_control(0x8c00);
    v.advance(2 * FRAME);
    let row = |y: usize| &v.pixels()[y * 320..][..320];
    let (a, b) = (row(0)[0], 0x760);
    assert_eq!(row(0), [a; 320]);
    assert_eq!(row(10)[..259], [a; 259]);
    assert_eq!(row(10)[259..], [b; 61]);
}

#[test]
fn control_half_after_dma_is_held_until_bus_release() {
    let mut v = setup();
    v.write_control(0x8154);
    v.advance(70 * LINE);
    v.write_control(0x9309);
    command(&mut v, 33, 0);
    for i in 1..=9 {
        v.dma_word(i);
    }
    // The trailing half of a long transfer must not redirect word nine.
    v.write_control(0x4040);
    v.advance(71 * LINE);
    v.write_control(0);
    v.write_data(10);
    assert_eq!(v.vram.words()[8], 9);
    assert_eq!(v.vram.words()[32], 10);
}

#[test]
fn byte_fill_only_updates_one_lane_of_the_cached_sat() {
    let mut v = setup();
    put(&mut v, 1, 2, &[0x1234]);
    v.write_control(0x8508);
    v.write_control(0x9301);
    v.write_control(0x9780);
    command(&mut v, 33, 0x1000);
    v.write_data(0x5500);
    assert_eq!(v.sat[1], 0x1255);
    assert_eq!(v.vram.words()[0x801], 0x55);
}

#[test]
fn large_dma_zero_length_carries_across_frame_checkpoints() {
    let mut v = setup();
    v.write_control(0x8154);
    command(&mut v, 33, 0);
    for i in 0..=u16::MAX {
        assert_eq!(v.dma_address(), Some(2 * u32::from(i)));
        v.dma_word(i);
    }
    let end = v.stall();
    assert!(end > FRAME);
    assert_eq!(v.dma_address(), None);
    v.advance(FRAME);
    let mut restored = checkpoint(&v);
    v.advance(end);
    restored.advance(end);
    assert_eq!(restored.dma_left, 0);
    assert_eq!(restored.vram.words()[32767], 65535);
    assert_eq!(restored.vram.words(), v.vram.words());
    assert_eq!(restored.pixels(), v.pixels());
}

#[test]
fn display_disable_preserves_pixels_before_the_write() {
    let mut v = setup();
    put(&mut v, 3, 0, &[0, 14]);
    put(&mut v, 1, 0, &[0x1111; 16]);
    v.write_control(0x8230);
    v.write_control(0x8407);
    v.write_control(0x8d3f);
    v.write_control(0x8154);
    v.advance(70 * LINE + 940);
    v.write_control(0x8114);
    v.advance(FRAME);
    assert_eq!(v.pixels()[..24], [0xe800; 24]);
    assert!(v.pixels()[24..].iter().all(|&p| p == 0));
}

#[test]
fn fifo_long_write_waits_once_and_rounds_relative_to_frame_start() {
    let mut v = setup();
    v.write_control(0x8154);
    let line = 38 * LINE;
    v.advance(FRAME + line);
    put(&mut v, 1, 0, &[1, 2, 3, 4]);
    // Both halves arrive at one instruction dispatch. The second wait starts
    // at the first release, and GX's 68K clock is rebased each frame.
    v.write_data(5);
    v.write_data(6);
    assert_eq!(v.stall(), (line + 970).div_ceil(7) * 7 - line);
}

#[test]
fn palette_dma_crossing_hblank_does_not_repaint_current_line() {
    let mut v = setup();
    v.write_control(0x8154);
    v.advance(70 * LINE);
    v.write_control(0x9305);
    command(&mut v, 35, 0);
    for _ in 0..5 {
        v.dma_word(14);
    }
    assert_eq!(v.stall(), 5 * LINE / 16);
    v.advance(71 * LINE);
    assert_eq!(v.pixels()[0], 0);
    assert_eq!(v.pixels()[256], 0xe800);
}

#[test]
fn dma_continuation_replaces_rather_than_extends_cpu_deadline() {
    for words in [7, 8, 9] {
        let mut v = setup();
        v.write_control(0x8154);
        let start = 70 * LINE;
        v.advance(start);
        v.write_control(0x9300 | words);
        command(&mut v, 33, 0);
        for i in 0..words {
            v.dma_word(i);
        }
        // Only a transfer that spills into another batch overwrites the
        // instruction's remaining time when the VDP next grabs the bus.
        let cost = 84;
        assert_eq!(
            v.resume_after(start + cost) - start,
            u64::from(words) * LINE / 8 + if words <= 8 { cost } else { 0 }
        );
    }
}

#[test]
fn status_samples_dma_fifo_and_blank_at_instruction_end_without_advancing() {
    let mut v = setup();
    v.write_control(0x8154);
    v.advance(70 * LINE + 210);
    put(&mut v, 3, 0, &[0]);
    assert_eq!(v.read_status_after(84) & 0x204, 0x204);
    assert_eq!(v.read_status() & 0x204, 0);
    v.advance(FRAME + 700);
    assert_eq!(v.read_status_after(84) & 128, 128);
    assert_eq!(v.read_status() & 128, 0);
    v.write_control(0x9301);
    v.write_control(0x9780);
    command(&mut v, 33, 0);
    v.write_data(0);
    assert_eq!(v.read_status_after(84) & 2, 0);
}

#[test]
fn fill_seed_spilling_past_line_executes_batch_and_frame_clears_busy() {
    let mut v = setup();
    for command in [0x8c81, 0x8154, 0x8f01, 0x9300, 0x9410, 0x9780] {
        v.write_control(command);
    }
    v.advance(FRAME - 120);
    command(&mut v, 33, 0);
    v.write_data(0xaaaa);
    assert_eq!(v.vram.words()[2047], 0xaaaa);
    assert_eq!(v.read_status() & 2, 2);
    v.advance(FRAME);
    assert_eq!(v.read_status() & 2, 0);
}

#[test]
fn bus_dma_can_finish_only_with_all_its_words_and_a_future_end() {
    let mut v = setup();
    v.write_control(0x8154);
    v.advance(70 * LINE);
    v.write_control(0x9309);
    command(&mut v, 33, 0);
    assert!(!v.dma_can_finish(), "no one would supply the words");
    for i in 0..9 {
        v.dma_word(i); // the ninth word spills into the next line
    }
    assert_ne!(v.dma_left, 0);
    assert!(v.dma_can_finish());
    v.dma_end = v.now;
    assert!(!v.dma_can_finish(), "the 68000 would resume in the past");
}
