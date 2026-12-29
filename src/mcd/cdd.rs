//! CD drive and its controller, from GX cdd.c. See the parent module for its
//! license.
//!
//! Subchannel data isn't emulated.
use super::Io;
use crate::{
    disc::{Disc, FRAMES, Kind as TrackKind},
    sound::{CD_FACTOR, Stream},
};
use retroflux_state::{Error, Kind, Reader, State, Writer};

/// Blocks before the first addressable one.
const LEAD_IN: i32 = 150;
/// The clock runs at three times the unit's cycles, so that a 75 Hz block is
/// a whole number.
const BLOCK_CYCLES: i64 = 2_000_000;
/// Blocks between commands to the mechanism and data, for a drive that was
/// already in the right place. Several games hang if it is any sooner.
const SETTLE: u32 = 12;
/// The most blocks that repeated seeks can add up to.
const LONGEST_WAIT: u32 = 1024;
/// A seek across the largest disc.
const SEEK: (u32, u32) = (120, 270_000);
/// Blocks skipped at a time while scanning.
const SCAN: i32 = 30;
const FULL_VOLUME: u16 = 0x400;
/// More than the samples in a video frame.
const BATCH: usize = 1024;

mod status {
    pub const STOP: u8 = 0;
    pub const PLAY: u8 = 1;
    pub const SEEK: u8 = 2;
    pub const SCAN: u8 = 3;
    pub const PAUSE: u8 = 4;
    pub const OPEN: u8 = 5;
    pub const TOC: u8 = 9;
    pub const EMPTY: u8 = 11;
    pub const END: u8 = 12;
}
/// What the reply describes when the drive has nothing to report.
const INVALID: u8 = 15;

pub(super) struct Cdd {
    clock: i64,
    status: u8,
    /// The status to take once a seek begins.
    pending: Option<u8>,
    latency: u32,
    block: i32,
    /// Track index, or the number of tracks past the last.
    track: u8,
    scan: i32,
    /// The next audio sample.
    sample: u32,
    fader: u16,
    fade_to: u16,
    out: [i32; 2],
    pub stream: Stream<CD_FACTOR>,
}

impl Default for Cdd {
    fn default() -> Self {
        Self {
            clock: 0,
            status: status::TOC,
            pending: None,
            latency: 0,
            block: 0,
            track: 0,
            scan: 0,
            sample: 0,
            fader: FULL_VOLUME,
            fade_to: FULL_VOLUME,
            out: [0; 2],
            stream: Stream::default(),
        }
    }
}

/// Two decimal digits, one in each byte.
fn digits(value: i32) -> u16 {
    (((value / 10 % 10) << 8) | (value % 10)) as u16
}

fn bcd(value: i32) -> u8 {
    (((value / 10 % 10) << 4) | (value % 10)) as u8
}

/// Minutes, seconds and blocks.
fn time(blocks: i32) -> [i32; 3] {
    let blocks = blocks.max(0);
    [blocks / 75 / 60, blocks / 75 % 60, blocks % 75]
}

/// What a drive that has stopped reports.
fn at_rest(disc: &Disc) -> u8 {
    if disc.is_none() {
        status::EMPTY
    } else {
        status::TOC
    }
}

impl Cdd {
    pub fn reset(&mut self, clock: u64, now: u64, disc: &Disc) {
        *self = Self {
            status: at_rest(disc),
            clock: (clock as i64 - now as i64) * 3,
            stream: std::mem::take(&mut self.stream),
            ..Self::default()
        };
    }

    /// Whether the drive reaches another block within `cycles`.
    pub fn due(&self, cycles: u64) -> bool {
        self.clock + cycles as i64 * 3 >= BLOCK_CYCLES
    }

    /// Turn for `cycles`. Returns whether the drive has reached another block.
    pub fn tick(&mut self, cycles: u64) -> bool {
        let due = self.due(cycles);
        self.clock += cycles as i64 * 3;
        if due {
            self.clock -= BLOCK_CYCLES;
        }
        due
    }

    pub fn fade_to(&mut self, volume: u16) {
        self.fade_to = volume;
    }

    pub fn fits(&self, disc: &Disc) -> bool {
        usize::from(self.track) <= disc.tracks().len()
    }

    /// Read the block under the head for the decoder.
    pub fn read_data(&self, disc: &mut Disc, subheader: Option<&mut [u8; 4]>, to: &mut [u8]) {
        if self.block >= 0 && disc.track(self.track).kind != TrackKind::Audio {
            disc.read_data(self.block as u32, subheader, to);
        }
    }

    fn seek_audio(&mut self, block: i32) {
        self.sample = block.max(0) as u32 * FRAMES;
    }

    /// The fader's 11-bit input has fewer steps above the smallest four.
    fn gain(&self) -> i32 {
        let coarse = self.fader & 0x7fc;
        i32::from(if coarse == 0 { self.fader & 3 } else { coarse })
    }

    fn output(&mut self, step: usize, level: [i32; 2]) {
        let old = std::mem::replace(&mut self.out, level);
        self.stream
            .add(step, [level[0] - old[0], level[1] - old[1]]);
    }
}

impl Io {
    /// Tell the console whether audio is playing.
    fn mute(&mut self, muted: bool) {
        self.gate.set8(0x36, muted.into());
    }

    fn disc_end(&mut self) {
        self.cdd.track = self.disc.tracks().len() as u8;
        self.cdd.status = status::END;
    }

    /// Handle the block that has just passed under the head.
    pub(super) fn cdd_update(&mut self, now: u64) {
        if self.cdd.latency > 0 {
            self.cdd.latency -= 1;
            self.cdc_decode([0; 4], now);
        } else if self.cdd.status == status::PLAY {
            if usize::from(self.cdd.track) >= self.disc.tracks().len() {
                self.cdd.status = status::END;
                return;
            }
            self.play_block(now);
        } else {
            self.cdc_decode([0; 4], now);
            if self.cdd.status == status::SCAN && !self.scan_blocks() {
                return;
            }
        }
        if let Some(status) = self.cdd.pending.take() {
            self.seek(status);
        }
    }

    fn play_block(&mut self, now: u64) {
        let track = self.disc.track(self.cdd.track);
        if track.kind == TrackKind::Audio {
            if self.cdd.block >= track.start {
                self.mute(false);
            }
            self.cdc_decode([0; 4], now);
        } else {
            let [m, s, f] = time(self.cdd.block + LEAD_IN).map(bcd);
            self.cdc_decode([m, s, f, track.kind as u8], now);
        }
        self.cdd.block += 1;
        if self.cdd.block >= track.end {
            self.cdd.track += 1;
            self.cdd.seek_audio(self.disc.track(self.cdd.track).start);
            self.mute(true);
        }
    }

    /// Move along the disc without reading it all. False at its end.
    fn scan_blocks(&mut self) -> bool {
        let track = self.disc.track(self.cdd.track);
        self.cdd.block += self.cdd.scan;
        if self.cdd.block >= track.end {
            let next = usize::from(self.cdd.track) + 1;
            if next >= self.disc.tracks().len() {
                self.cdd.block = self.disc.end();
                self.disc_end();
                self.mute(true);
                return false;
            }
            self.cdd.track = next as u8;
            self.cdd.block = self.disc.track(self.cdd.track).start;
        } else if self.cdd.block < track.start {
            if self.cdd.track > 0 {
                self.cdd.track -= 1;
                self.cdd.block = self.disc.track(self.cdd.track).end;
            } else {
                self.cdd.block = 0;
            }
        }
        let audio = self.disc.track(self.cdd.track).kind == TrackKind::Audio;
        if audio {
            self.cdd.seek_audio(self.cdd.block);
        }
        self.mute(!audio);
        true
    }

    fn seek(&mut self, status: u8) {
        let number = |a| i32::from(self.gate.get8(a)) * 10 + i32::from(self.gate.get8(a + 1));
        let block = (number(0x44) * 60 + number(0x46)) * 75 + number(0x48) - LEAD_IN;
        let block = block.min(self.disc.end());
        let cdd = &mut self.cdd;
        if cdd.latency == 0 {
            cdd.latency = SETTLE;
        }
        cdd.latency += block.abs_diff(cdd.block) * SEEK.0 / SEEK.1;
        cdd.latency = cdd.latency.min(LONGEST_WAIT);
        cdd.block = block;
        let tracks = self.disc.tracks();
        cdd.track = tracks
            .iter()
            .position(|t| block < t.end)
            .unwrap_or(tracks.len()) as u8;
        let track = self.disc.track(cdd.track);
        if track.kind == TrackKind::Audio {
            cdd.seek_audio(block.max(track.start));
        }
        cdd.status = status;
        self.mute(true);
    }

    fn reply_time(&mut self, blocks: i32) {
        for (a, value) in [0x3a, 0x3c, 0x3e].into_iter().zip(time(blocks)) {
            self.gate.set(a, digits(value));
        }
    }

    /// Reply that the drive is busy or empty, and nothing more.
    fn reply_invalid(&mut self, status: u8) {
        self.gate.set(0x38, u16::from_be_bytes([status, INVALID]));
        for a in [0x3a, 0x3c, 0x3e] {
            self.gate.set(a, 0);
        }
        self.gate.set(0x40, !u16::from(status + INVALID) & 15);
    }

    /// Whether the head is on data, for the reply's last digit.
    fn block_flags(&mut self) {
        let data = self.disc.track(self.cdd.track).kind != TrackKind::Audio;
        self.gate.set8(0x40, if data { 4 } else { 0 });
    }

    /// Reply with the head's position on the disc or in its track.
    fn reply_position(&mut self, relative: bool) {
        self.reply_time(if relative {
            (self.cdd.block - self.disc.track(self.cdd.track).start).abs()
        } else {
            self.cdd.block + LEAD_IN
        });
        self.block_flags();
    }

    fn reply_track(&mut self) {
        let tracks = self.disc.tracks().len();
        let track = usize::from(self.cdd.track) + 1;
        self.gate.set(
            0x3a,
            if track <= tracks {
                digits(track as i32)
            } else {
                0x0a0a
            },
        );
    }

    fn reply_status(&mut self) {
        // The command is one block ahead of the drive.
        if self.cdd.latency > 3 {
            return;
        }
        let status = self.cdd.status;
        self.gate.set8(0x38, status);
        if status == status::STOP || status > status::PAUSE {
            return;
        }
        match self.gate.get8(0x39) {
            INVALID => {
                self.gate.set8(0x39, 0);
                self.reply_position(false);
            }
            0 => self.reply_position(false),
            1 => self.reply_position(true),
            2 => self.reply_track(),
            _ => (),
        }
    }

    /// Answer a question about the disc. False if there is no such question.
    fn reply_contents(&mut self) -> bool {
        let question = self.gate.get8(0x45);
        if question > 6 {
            return false;
        }
        let head = |answer| u16::from_be_bytes([self.cdd.status, answer]);
        self.gate.set(0x38, head(question));
        let invalid = head(INVALID);
        if question < 2 {
            self.reply_position(question == 1);
            return true;
        }
        self.reply_time(0);
        self.gate.set8(0x40, 0);
        match question {
            2 => self.reply_track(),
            3 => self.reply_time(self.disc.end() + LEAD_IN),
            4 => {
                self.gate.set(0x3a, 1);
                let last = self.disc.tracks().len();
                self.gate.set(0x3c, digits(last as i32));
            }
            5 => {
                let number =
                    usize::from(self.gate.get8(0x46)) * 10 + usize::from(self.gate.get8(0x47));
                let track = number
                    .checked_sub(1)
                    .and_then(|i| self.disc.tracks().get(i))
                    .copied();
                if let Some(track) = track {
                    self.reply_time(track.start + LEAD_IN);
                    if track.kind != TrackKind::Audio {
                        self.gate.merge8(0x3e, 8, 8);
                    }
                    self.gate.set8(0x40, (number % 10) as u8);
                } else {
                    self.gate.set(0x38, invalid);
                }
            }
            _ => (),
        }
        true
    }

    fn set_status(&mut self, status: u8) {
        self.cdd.status = status;
        self.gate.set8(0x38, status);
    }

    /// Return the head to the start.
    fn park(&mut self, status: u8, reply: u8) {
        self.mute(true);
        self.cdd.status = status;
        self.reply_invalid(reply);
        self.cdd.track = 0;
        self.cdd.block = 0;
    }

    /// Act on the ten digits in the command registers.
    pub(super) fn cdd_command(&mut self) {
        match self.gate.get8(0x42) & 15 {
            0 => self.reply_status(),
            1 | 12 => return self.park(at_rest(&self.disc), status::STOP),
            2 => {
                if !self.reply_contents() {
                    return;
                }
            }
            command @ (3 | 4) => {
                self.reply_invalid(status::SEEK);
                self.cdd.pending = Some(if command == 3 {
                    status::PLAY
                } else {
                    status::PAUSE
                });
                return;
            }
            6 | 10 => {
                self.mute(true);
                self.set_status(status::PAUSE);
            }
            7 => self.set_status(status::PLAY),
            command @ (8 | 9) => {
                self.cdd.scan = if command == 8 { SCAN } else { -SCAN };
                self.set_status(status::SCAN);
            }
            13 => return self.park(status::OPEN, status::OPEN),
            _ => self.gate.set8(0x38, self.cdd.status),
        }
        let sum = (0x38..=0x40).fold(0_u8, |sum, a| sum.wrapping_add(self.gate.get8(a)));
        self.gate.set8(0x41, !sum & 15);
    }

    /// Play the frame's CD audio.
    pub(super) fn cdd_render(&mut self, samples: usize) {
        let needed = (self.cdd.stream.steps_needed(samples) as usize).min(BATCH);
        let playing =
            self.gate.get8(0x36) == 0 && usize::from(self.cdd.track) < self.disc.tracks().len();
        if !playing {
            self.cdd.output(0, [0; 2]);
        } else {
            let mut batch = [[0_i16; 2]; BATCH];
            self.disc
                .read_audio(self.cdd.track, self.cdd.sample, &mut batch[..needed]);
            let cdd = &mut self.cdd;
            for (i, sample) in batch[..needed].iter().enumerate() {
                let gain = cdd.gain();
                cdd.output(i, sample.map(|v| i32::from(v) * gain / 1024));
                cdd.sample += 1;
                if cdd.fader == 0 && cdd.fade_to == 0 {
                    break;
                }
                cdd.fader = match cdd.fader.cmp(&cdd.fade_to) {
                    std::cmp::Ordering::Less => cdd.fader + 1,
                    std::cmp::Ordering::Equal => cdd.fader,
                    std::cmp::Ordering::Greater => cdd.fader - 1,
                };
            }
        }
        self.cdd.stream.end(needed);
    }
}

impl State for Cdd {
    const SIZE: usize = i64::SIZE
        + 3 * u8::SIZE
        + 3 * u32::SIZE
        + i32::SIZE
        + 2 * u16::SIZE
        + 2 * i32::SIZE
        + Stream::<CD_FACTOR>::SIZE;
    fn encode(&self, w: &mut Writer<'_>) -> retroflux_state::Result<()> {
        w.write(&self.clock)?;
        w.write(&self.status)?;
        w.write(&self.pending.unwrap_or(0))?;
        w.write(&self.track)?;
        w.write(&self.latency)?;
        w.write(&self.block)?;
        w.write(&self.scan)?;
        w.write(&self.sample)?;
        w.write(&self.fader)?;
        w.write(&self.fade_to)?;
        w.write(&self.out)?;
        w.write(&self.stream)
    }
    fn decode(r: &mut Reader<'_>) -> retroflux_state::Result<Self> {
        let cdd = Self {
            clock: r.read()?,
            status: r.read()?,
            pending: Some(r.read::<u8>()?).filter(|&status| status != 0),
            track: r.read()?,
            latency: r.read()?,
            block: r.read()?,
            scan: r.read()?,
            sample: r.read()?,
            fader: r.read()?,
            fade_to: r.read()?,
            out: r.read()?,
            stream: r.read()?,
        };
        // Longest disc that the drive accepts, in blocks.
        const LIMIT: i32 = 99 * 60 * 75;
        if cdd.clock.unsigned_abs() > 1 << 40
            || cdd.latency > LONGEST_WAIT
            || !(-LIMIT..=2 * LIMIT).contains(&cdd.block)
            || cdd.scan.abs() > SCAN
            || cdd.sample > 2 * LIMIT as u32 * FRAMES
        {
            return Err(Error::new(
                r.position(),
                Kind::Invariant("invalid CD drive state"),
            ));
        }
        Ok(cdd)
    }
}

#[cfg(test)]
mod tests {
    use super::{super::*, *};

    #[test]
    fn positions_split_into_decimal_digits() {
        assert_eq!(time(61 * 75 + 9), [1, 1, 9]);
        assert_eq!(digits(59), 0x0509);
        assert_eq!(bcd(74), 0x74);
    }

    #[test]
    fn a_stopped_drive_tells_whether_it_has_a_disc() {
        for (disc, status) in [(Disc::none(), status::EMPTY), (Disc::blank(), status::TOC)] {
            let mut mcd = Mcd::new(&vec![0; BIOS_BYTES], disc, Default::default());
            let mut report = |command| {
                mcd.io.gate.set8(0x42, command);
                mcd.io.cdd_command();
                mcd.io.gate.set8(0x42, 0);
                mcd.io.cdd_command();
                mcd.io.gate.get8(0x38)
            };
            // At power-on, then after both commands that stop it.
            assert_eq!([0, 1, 12].map(&mut report), [status; 3]);
        }
    }
}
