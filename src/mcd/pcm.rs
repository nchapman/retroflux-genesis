//! RF5C164 sample player, from GX pcm.c. See the parent module for its
//! license.
use super::gate::TICK;
use crate::sound::{PCM_FACTOR, Stream};
use retroflux_state::{Reader, State, Writer};

const RAM_BYTES: usize = 0x10000;
/// Fraction bits in a channel's address.
const FRACTION: u32 = 11;
/// Marks the end of a sample.
const LOOP: u8 = 0xff;

#[derive(Clone, Copy, Default)]
struct Channel {
    volume: u8,
    pan: u8,
    step: u16,
    repeat: u16,
    start: u8,
    address: u32,
}

impl Channel {
    fn index(self) -> usize {
        (self.address >> FRACTION) as usize & (RAM_BYTES - 1)
    }

    fn restart(&mut self) {
        self.address = u32::from(self.start) << (8 + FRACTION);
    }

    fn sample(&mut self, ram: &[u8; RAM_BYTES]) -> [i32; 2] {
        let mut data = ram[self.index()];
        if data == LOOP {
            self.address = u32::from(self.repeat) << FRACTION;
            data = ram[usize::from(self.repeat)];
            if data == LOOP {
                return [0; 2];
            }
        } else {
            self.address = self.address.wrapping_add(self.step.into());
        }
        let magnitude = i32::from(data & 0x7f);
        let level = if data & 0x80 != 0 {
            magnitude
        } else {
            -magnitude
        } * i32::from(self.volume);
        [self.pan & 15, self.pan >> 4].map(|pan| (level * i32::from(pan)) >> 5)
    }
}

pub(super) struct Pcm {
    channels: [Channel; 8],
    ram: Box<[u8; RAM_BYTES]>,
    enabled: bool,
    /// Channels that are playing.
    playing: u8,
    selected: u8,
    bank: u8,
    out: [i32; 2],
    /// How far the chip has run.
    at: u64,
    pub stream: Stream<PCM_FACTOR>,
}

impl Default for Pcm {
    fn default() -> Self {
        Self {
            channels: [Channel {
                pan: 0xff,
                ..Channel::default()
            }; 8],
            ram: crate::boxed(),
            enabled: false,
            playing: 0,
            selected: 0,
            bank: 0,
            out: [0; 2],
            at: 0,
            stream: Stream::default(),
        }
    }
}

impl Pcm {
    pub fn reset(&mut self, frame: u64) {
        *self = Self {
            at: frame,
            ..Self::default()
        };
    }

    pub fn at_boundary(&self, now: u64) -> bool {
        self.at == now
    }

    fn run(&mut self, samples: u64) {
        let samples = samples as usize;
        if self.enabled {
            for i in 0..samples {
                let mut sum = [0; 2];
                for (n, channel) in self.channels.iter_mut().enumerate() {
                    if self.playing & (1 << n) != 0 {
                        let level = channel.sample(&self.ram);
                        sum[0] += level[0];
                        sum[1] += level[1];
                    }
                }
                self.output(i, sum.map(|v| v.clamp(-32768, 32767)));
            }
        } else {
            self.output(0, [0; 2]);
        }
        self.stream.end(samples);
        self.at += samples as u64 * TICK;
    }

    fn output(&mut self, sample: usize, level: [i32; 2]) {
        let old = std::mem::replace(&mut self.out, level);
        self.stream
            .add(sample, [level[0] - old[0], level[1] - old[1]]);
    }

    fn sync(&mut self, now: u64) {
        if now > self.at {
            self.run((now - self.at).div_ceil(TICK));
        }
    }

    /// Finish a frame that ends at `now` and needs `samples` of output.
    pub fn finish(&mut self, now: u64, samples: usize) {
        let needed = self.stream.steps_needed(samples);
        if needed > 0 {
            self.run(needed);
        }
        self.at = now;
    }

    /// Write to the selected 4 KiB of the chip's memory.
    pub fn store(&mut self, a: usize, value: u8) {
        self.ram[usize::from(self.bank) << 12 | (a & 0xfff)] = value;
    }

    pub fn write(&mut self, a: u32, value: u8, now: u64) {
        self.sync(now);
        if a >= 0x1000 {
            self.store(a as usize, value);
            return;
        }
        let bit = 1 << self.selected;
        let channel = &mut self.channels[usize::from(self.selected)];
        let word = u16::from(value);
        match a {
            0 => channel.volume = value,
            1 => channel.pan = value,
            2 => channel.step = (channel.step & 0xff00) | word,
            3 => channel.step = (channel.step & 0xff) | (word << 8),
            4 => channel.repeat = (channel.repeat & 0xff00) | word,
            5 => channel.repeat = (channel.repeat & 0xff) | (word << 8),
            6 => {
                channel.start = value;
                if self.playing & bit == 0 {
                    channel.restart();
                }
            }
            7 => {
                if value & 0x40 != 0 {
                    self.selected = value & 7;
                } else {
                    self.bank = value & 15;
                }
                self.enabled = value & 0x80 != 0;
            }
            8 => {
                self.playing = !value;
                for (n, channel) in self.channels.iter_mut().enumerate() {
                    if value & (1 << n) != 0 {
                        channel.restart();
                    }
                }
            }
            _ => (),
        }
    }

    /// When the next sample can change what the chip reads as.
    pub fn steady_until(&self) -> u64 {
        self.at + 1
    }

    pub fn read(&mut self, a: u32, now: u64) -> u8 {
        self.sync(now);
        match a {
            0x1000.. => self.ram[usize::from(self.bank) << 12 | (a as usize & 0xfff)],
            0x10..0x20 => {
                let index = self.channels[(a as usize >> 1) & 7].index();
                if a & 1 != 0 {
                    (index >> 8) as u8
                } else {
                    index as u8
                }
            }
            _ => 0xff,
        }
    }
}

impl State for Channel {
    const SIZE: usize = 3 * u8::SIZE + 2 * u16::SIZE + u32::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.volume)?;
        w.write(&self.pan)?;
        w.write(&self.step)?;
        w.write(&self.repeat)?;
        w.write(&self.start)?;
        w.write(&self.address)
    }
    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        Ok(Self {
            volume: r.read()?,
            pan: r.read()?,
            step: r.read()?,
            repeat: r.read()?,
            start: r.read()?,
            address: r.read()?,
        })
    }
}

impl State for Pcm {
    const SIZE: usize = 8 * Channel::SIZE
        + RAM_BYTES
        + bool::SIZE
        + 3 * u8::SIZE
        + 2 * i32::SIZE
        + u64::SIZE
        + Stream::<PCM_FACTOR>::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.channels)?;
        w.bytes(&self.ram[..])?;
        w.write(&self.enabled)?;
        w.write(&self.playing)?;
        w.write(&self.selected)?;
        w.write(&self.bank)?;
        w.write(&self.out)?;
        w.write(&self.at)?;
        w.write(&self.stream)
    }
    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        let channels = r.read()?;
        let mut ram = crate::boxed();
        ram.copy_from_slice(r.bytes(RAM_BYTES)?);
        Ok(Self {
            channels,
            ram,
            enabled: r.read()?,
            playing: r.read()?,
            selected: r.read::<u8>()? & 7,
            bank: r.read::<u8>()? & 15,
            out: r.read()?,
            at: r.read()?,
            stream: r.read()?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_restarts_the_sample_at_its_loop_point() {
        let mut ram = crate::boxed();
        ram[..4].copy_from_slice(&[0x81, 0x02, LOOP, 0x90]);
        let mut channel = Channel {
            volume: 32,
            pan: 0x21,
            step: 1 << FRACTION,
            repeat: 3,
            ..Channel::default()
        };
        let heard: Vec<_> = (0..4).map(|_| channel.sample(&ram)).collect();
        // The marker reads its replacement without stepping past it.
        assert_eq!(heard, [[1, 2], [-2, -4], [16, 32], [16, 32]]);
    }
}
