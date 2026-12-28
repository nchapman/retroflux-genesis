use super::*;
use crate::model::Model;

fn chip() -> Ym2413 {
    let mut chip = Ym2413::new();
    chip.enable(1);
    chip
}

/// Hold a note of an instrument at full volume.
fn play(chip: &mut Ym2413, instrument: u8) {
    chip.write_register(0x30, instrument << 4);
    chip.write_register(0x10, 0x80);
    chip.write_register(0x20, 0x19);
}

fn sample(chip: &mut Ym2413) -> i32 {
    let mut level = [0];
    chip.play(&mut level);
    level[0]
}

fn snapshot(chip: &Ym2413) -> Vec<u8> {
    let mut bytes = vec![0; Ym2413::SIZE];
    let mut w = Writer::new(&mut bytes);
    w.write(chip).unwrap();
    w.finish().unwrap();
    bytes
}

fn restored(bytes: &[u8]) -> Ym2413 {
    let mut r = Reader::new(bytes);
    let chip = r.read().unwrap();
    r.finish().unwrap();
    chip
}

fn loudest(chip: &mut Ym2413, samples: usize) -> i32 {
    (0..samples).map(|_| sample(chip).abs()).max().unwrap()
}

#[test]
fn every_instrument_sounds_until_its_note_ends() {
    for instrument in 1..16 {
        let mut chip = chip();
        assert_eq!(loudest(&mut chip, 100), 0);
        play(&mut chip, instrument);
        assert!(loudest(&mut chip, 5000) > 1000, "instrument {instrument}");
        chip.write_register(0x20, 0x09);
        loudest(&mut chip, 200_000);
        assert_eq!(loudest(&mut chip, 100), 0, "instrument {instrument}");
    }
}

#[test]
fn programs_define_the_first_instrument() {
    let mut chip = chip();
    play(&mut chip, 0);
    assert_eq!(loudest(&mut chip, 5000), 0);
    for (register, value) in tables::INSTRUMENTS[2].into_iter().enumerate() {
        chip.write_register(register as u8, value);
    }
    let mut preset = self::chip();
    play(&mut preset, 3);
    // Damping the silent note took one sample in each.
    chip.write_register(0x20, 0x09);
    chip.write_register(0x20, 0x19);
    assert!(loudest(&mut chip, 5000) > 1000);
    assert_eq!(
        chip.channels[0].slots[0].multiple,
        preset.channels[0].slots[0].multiple
    );
    assert_eq!(
        chip.channels[0].slots[1].step,
        preset.channels[0].slots[1].step
    );
}

#[test]
fn drums_take_the_last_three_channels() {
    for drum in 0..5 {
        let mut chip = chip();
        for (register, value) in [(0x16, 0x20), (0x17, 0x50), (0x18, 0xc0)] {
            chip.write_register(register, value);
            chip.write_register(register + 0x10, 5);
        }
        chip.write_register(0x0e, RHYTHM);
        assert_eq!(loudest(&mut chip, 100), 0);
        chip.write_register(0x0e, RHYTHM | 1 << drum);
        assert!(loudest(&mut chip, 5000) > 1000, "drum {drum}");
        chip.write_register(0x0e, 0);
        assert!(chip.channels[6..].iter().all(|c| c.slots[1].stage <= 1));
    }
}

#[test]
fn a_disabled_chip_keeps_time_in_silence() {
    let mut chip = chip();
    play(&mut chip, 3);
    chip.enable(0);
    assert_eq!(chip.status(), 0xf8);
    assert_eq!(loudest(&mut chip, 5000), 0);
    chip.enable(1);
    assert_eq!(chip.status(), 0xf9);
    assert!(loudest(&mut chip, 100) > 1000);
}

#[test]
fn samples_before_a_write_do_not_hear_it() {
    let mut sound = Sound::new(Model::Sms);
    let mut chip = chip();
    chip.write_address(0x0e);
    chip.write_data(SAMPLE + 1, RHYTHM, &mut sound);
    assert_eq!(chip.next, 2 * SAMPLE);
    assert_eq!(chip.count, 2);
    chip.write_data(2 * SAMPLE, 0, &mut sound);
    assert_eq!(chip.count, 2);
}

/// GX clocks the chip but starts the next frame on the same sample.
#[test]
fn a_write_after_the_frame_does_not_play_the_sample_before_it() {
    let mut sound = Sound::new(Model::Sms);
    let mut chip = chip();
    let end = sound.frame_end();
    chip.run(end, &mut sound);
    let [next, count] = [chip.next, u64::from(chip.count)];
    chip.write_data(next + 1, 0, &mut sound);
    assert_eq!([chip.next, u64::from(chip.count)], [next, count + 1]);
}

#[test]
fn state_resumes_the_same_sound() {
    let mut chip = chip();
    play(&mut chip, 5);
    chip.write_register(0x0e, 0x3f);
    loudest(&mut chip, 777);
    let mut copy = restored(&snapshot(&chip));
    for _ in 0..3000 {
        assert_eq!(sample(&mut copy), sample(&mut chip));
    }
}

#[test]
fn a_block_sounds_like_its_samples() {
    // With drums and a vibrato note, with a plain note, and after it ends.
    for (register, value) in [(0x0e, 0x3f), (0x0e, 0), (0x20, 0x09)] {
        let mut chip = chip();
        play(&mut chip, 3);
        chip.write_register(0x32, 0xc0);
        chip.write_register(0x22, 0x15);
        loudest(&mut chip, 777);
        chip.write_register(register, value);
        let mut single = restored(&snapshot(&chip));
        for _ in 0..1000 {
            let mut block = [0; BLOCK];
            chip.play(&mut block);
            assert_eq!(block, std::array::from_fn(|_| sample(&mut single)));
            assert_eq!(snapshot(&chip), snapshot(&single));
        }
    }
}

/// Envelopes and pitch stay in range whatever a program writes.
#[test]
fn any_program_leaves_a_valid_state() {
    let mut chip = chip();
    let mut seed = 1_u32;
    for _ in 0..20_000 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        chip.write_register((seed >> 24) as u8 & 0x3f, (seed >> 16) as u8);
        for _ in 0..seed >> 8 & 15 {
            assert!(sample(&mut chip).abs() <= 32 * 2042);
        }
        assert!(chip.valid());
        for channel in &chip.channels {
            assert!(channel.valid() && channel.slots.iter().all(Slot::valid));
        }
    }
}
