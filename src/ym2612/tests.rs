use super::*;
use crate::timing::FRAME;

fn write(ym: &mut Ym2612, at: u64, reg: u8, value: u8) {
    ym.write(at, at - at % FRAME, 0, reg);
    ym.write(at, at - at % FRAME, 1, value);
}

#[test]
fn dac_uses_last_address_across_ports_and_preserves_muted_ladder_bias() {
    let mut ym = Ym2612::default();
    ym.write(0, 0, 2, 0xb6);
    ym.write(0, 0, 1, 0x80);
    write(&mut ym, 1, 0x2b, 0x80);
    write(&mut ym, SAMPLE, 0x2a, 0);
    ym.write(SAMPLE + 1, 0, 3, 255);
    ym.advance(3 * SAMPLE);
    assert_eq!(
        ym.drain().collect::<Vec<_>>(),
        [
            (0, [768, 768]),
            (SAMPLE, [-7648, 512]),
            (2 * SAMPLE, [8896, 768]),
        ]
    );
    assert_eq!(ym.drain().next(), None);
}

#[test]
fn crossing_instruction_clocks_but_does_not_present_the_lookahead_sample() {
    let mut fm = Ym2612::default();
    // A Z80 write ending 90 ticks late has already clocked the sample
    // at +72 before GX drains only the samples due for the first frame.
    write(&mut fm, FRAME + 90, 0x2b, 0x80);
    assert_eq!(
        fm.finish_frame(FRAME).count() as u64,
        FRAME.div_ceil(SAMPLE)
    );
    assert_eq!(fm.chip.eg_clock, ((FRAME.div_ceil(SAMPLE) + 1) % 3) as u8);
    assert_eq!(fm.finish_frame(2 * FRAME).next().unwrap().0, FRAME + 72);
}

#[test]
fn busy_is_frame_relative_but_sample_phase_carries_over() {
    let mut ym = Ym2612::default();
    ym.advance(FRAME);
    assert_eq!(ym.drain().count(), 889);
    write(&mut ym, FRAME + 1, 0x21, 0);
    let until = FRAME + 33 * CLOCK;
    assert_eq!(ym.read(until - 1, 1), 0);
    assert_eq!(ym.read(until - 1, 0), 128);
    assert_eq!(ym.read(until, 0), 0);
    assert_eq!(ym.drain().next(), Some((FRAME + 72, [768; 2])));
}

#[test]
fn timer_status_is_sticky_and_clears_independently() {
    let mut ym = Ym2612::default();
    for (reg, value) in [(0x24, 255), (0x25, 2), (0x26, 255), (0x27, 15)] {
        write(&mut ym, 0, reg, value);
    }
    assert_eq!(ym.read(SAMPLE, 0), 128);
    assert_eq!(ym.read(2 * SAMPLE, 0), 1);
    assert_eq!(ym.read(15 * SAMPLE, 0), 1);
    assert_eq!(ym.read(16 * SAMPLE, 0), 3);
    write(&mut ym, 16 * SAMPLE, 0x27, 16);
    assert_eq!(ym.read(18 * SAMPLE, 0), 2);
    write(&mut ym, 18 * SAMPLE, 0x27, 32);
    assert_eq!(ym.read(20 * SAMPLE, 0), 0);
}

fn voice() -> Ym2612 {
    let mut ym = Ym2612::default();
    for slot in 0..4 {
        for (reg, value) in [
            (0x30, 1 + slot),
            (0x40, 5 * slot),
            (0x50, 31),
            (0x60, 145),
            (0x80, 99),
        ] {
            write(&mut ym, 0, reg + 4 * slot, value);
        }
    }
    for (reg, value) in [
        (0x22, 15),
        (0xa4, 36),
        (0xa0, 220),
        (0xb4, 183),
        (0x28, 240),
    ] {
        write(&mut ym, 0, reg, value);
    }
    ym
}

#[test]
fn feedback_and_delayed_modulation_across_algorithm_changes() {
    // Weighted left-channel sums from GX 51348f6 YM2612Update, discrete DAC.
    let expected = [
        5143744, 3818944, 4998272, 6387040, 4340704, 2179136, 2488384, -1087040,
    ];
    let mut ym = voice();
    for (algorithm, reference) in expected.into_iter().enumerate() {
        let at = algorithm as u64 * 128 * SAMPLE;
        write(&mut ym, at, 0xb0, 40 + algorithm as u8);
        ym.advance(at + 128 * SAMPLE);
        assert_eq!(
            weighted_left(&mut ym),
            i64::from(reference),
            "algorithm {algorithm}"
        );
    }
}

fn weighted_left(ym: &mut Ym2612) -> i64 {
    ym.drain()
        .enumerate()
        .map(|(i, (_, [left, _]))| (i as i64 + 1) * i64::from(left))
        .sum()
}

#[test]
fn channel_three_timer_keying_then_manual_split_with_ssg_envelopes() {
    let mut ym = Ym2612::default();
    for slot in 0..4 {
        for (reg, value) in [
            (0x32, 0x21 + slot),
            (0x42, 5 * slot),
            (0x52, 31),
            (0x62, 31),
            (0x82, 0x3f),
            (0x92, 10 + slot),
        ] {
            write(&mut ym, 0, reg + 4 * slot, value);
        }
    }
    for (reg, value) in [
        (0x22, 15),
        (0xa6, 36),
        (0xa2, 220),
        (0xb6, 199),
        (0xb2, 61),
        (0xac, 24),
        (0xa8, 20),
        (0xac, 38),
        (0xa9, 47),
        (0xac, 42),
        (0xaa, 235),
        (0x24, 252),
        (0x25, 1),
        (0x27, 0x85),
    ] {
        write(&mut ym, 0, reg, value);
    }
    // Reference sums from the same discrete GX build, 1,000 samples per mode.
    ym.advance(1000 * SAMPLE);
    assert_eq!(weighted_left(&mut ym), 272348864);
    write(&mut ym, 1000 * SAMPLE, 0x27, 0x40);
    write(&mut ym, 1000 * SAMPLE, 0x28, 0xf2);
    ym.advance(2000 * SAMPLE);
    assert_eq!(weighted_left(&mut ym), 205587072);
}

#[test]
fn checkpoint_continues_pending_audio_and_envelopes() {
    let mut ym = voice();
    write(&mut ym, 0, 0x90, 14);
    write(&mut ym, 0, 0xb0, 45);
    ym.advance(123 * SAMPLE + 1);
    let mut bytes = vec![0xff; Ym2612::SIZE];
    retroflux_state::encode(&ym, &mut bytes).unwrap();
    let used = Chip::SIZE + u16::SIZE + ym.pending.len() * <[i32; 2]>::SIZE;
    assert!(bytes[used..].iter().all(|&b| b == 0));
    // Only the declared samples participate in restore.
    bytes[used..].fill(0xaa);
    let mut copy: Ym2612 = retroflux_state::decode(&bytes).unwrap();
    for device in [&mut ym, &mut copy] {
        write(device, 230 * SAMPLE, 0x28, 0);
        device.advance(FRAME);
    }
    assert!(ym.drain().eq(copy.drain()));
    bytes[Chip::SIZE..Chip::SIZE + 2].fill(255);
    assert!(retroflux_state::decode::<Ym2612>(&bytes).is_err());
}

#[test]
fn cached_tuning_follows_every_register_write_and_the_lfo() {
    let mut cached = Ym2612::default();
    let mut fresh = Ym2612::default();
    let mut seed = 1u32;
    let mut random = || {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        seed >> 16
    };
    for i in 0..20_000 {
        let at = i * 700; // up to two writes a sample, leaving short batches
        let port = random() as u8 & 2;
        let reg = match random() % 4 {
            0 => 0x20 + random() % 16,
            1 => 0x28,
            2 => 0x2a,
            _ => 0x30 + random() % 0x88,
        };
        let value = random() as u8;
        fresh.tuning = None;
        for ym in [&mut cached, &mut fresh] {
            ym.write(at, at - at % FRAME, port, reg as u8);
            ym.write(at, at - at % FRAME, port | 1, value);
        }
        assert!(cached.drain().eq(fresh.drain()), "write {i}");
        let phases = |ym: &Ym2612| {
            let ops = ym.chip.channels.each_ref().map(|ch| ch.ops.each_ref());
            ops.map(|ops| ops.map(|op| op.position()))
        };
        assert_eq!(phases(&cached), phases(&fresh), "write {i}");
    }
}

#[test]
fn a_silent_channel_renders_nothing_and_keeps_its_state() {
    for algorithm in 0..8 {
        let mut channel = Channel {
            algorithm: 0x38 | algorithm,
            pan_mod: 0xff,
            ..Channel::default()
        };
        assert!(channel.silent());
        assert_eq!(channel.render(63), 0);
        assert_eq!((channel.feedback, channel.memory), ([0; 2], 0));
        channel.memory = 32;
        assert!(!channel.silent());
        channel.memory = 0;
        channel.feedback[1] = 32;
        assert!(!channel.silent());
    }
}
