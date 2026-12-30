//! Ogg Vorbis audio tracks. See the parent module for its license.
//!
//! What a song sounds like depends only on where it is read, never on what was
//! read before, so that a restored state continues exactly.
use lewton::{inside_ogg::OggStreamReader, samples::InterleavedSamples};
use std::{
    fs::File,
    io::{BufReader, Read as _, Seek as _, SeekFrom},
};

/// The only kind of audio that a CD can hold, and so that GX accepts.
const RATE: u32 = 44_100;
/// The longest page, with its header.
const PAGE: u64 = 27 + 255 + 255 * 255;
/// How far before a sample to look for a page that ends before it.
const BACK: u64 = 16_384;
/// How far into a song to decode from its start if seeking fails. Seeking there
/// can run into the headers. Further on, the song is damaged, and this would
/// take too long for every frame.
const OPENING: u64 = 20 * RATE as u64;

type Packets = OggStreamReader<BufReader<File>>;

/// Decodes one song from anywhere in it.
pub(super) struct Song {
    packets: Packets,
    /// Decoded samples, and where the first of them is.
    ready: Vec<[i16; 2]>,
    start: u64,
    length: u64,
    /// The block that the last seek was for.
    sought: Option<u64>,
    /// A block, and where in the song the damage that a seek for it runs into
    /// starts. Searching a damaged part can take longer than a frame.
    damage: Option<(u64, u64)>,
}

/// Seeks for any sample in the same block do the same.
fn block(at: u64) -> u64 {
    at / BACK
}

fn open(file: &File) -> Option<Packets> {
    let mut file = file.try_clone().ok()?;
    file.rewind().ok()?;
    OggStreamReader::new(BufReader::new(file)).ok()
}

/// The next packet's samples, or nothing at the end or a damaged part.
fn decode(packets: &mut Packets) -> Option<Vec<[i16; 2]>> {
    let packet: InterleavedSamples<f32> = packets.read_dec_packet_generic().ok()??;
    // GX's integer decoder rounds down.
    let level = |v: f32| (v * 32768.0).floor() as i16;
    let pairs = packet.samples.as_chunks::<2>().0;
    Some(pairs.iter().map(|pair| pair.map(level)).collect())
}

/// Samples in a song that a CD could hold, or nothing if this isn't one.
pub(super) fn length(file: &File) -> Option<u64> {
    let head = open(file)?;
    if head.ident_hdr.audio_sample_rate != RATE || head.ident_hdr.audio_channels != 2 {
        return None;
    }
    last_position(file, head.stream_serial())
}

/// Each page tells how many samples there are up to its end.
fn last_position(mut file: &File, serial: u32) -> Option<u64> {
    let size = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(size.saturating_sub(2 * PAGE)))
        .ok()?;
    let mut tail = Vec::new();
    file.take(2 * PAGE).read_to_end(&mut tail).ok()?;
    let found = tail.windows(18).rev().find_map(|page| {
        let (head, position) = page.split_at(6);
        let (position, stream) = position.split_first_chunk::<8>()?;
        let position = u64::from_le_bytes(*position);
        // A page in which no packet ends has no position.
        (head.starts_with(b"OggS\0") && *stream == serial.to_le_bytes() && position != u64::MAX)
            .then_some(position)
    });
    found.filter(|&length| length > 0)
}

impl Song {
    pub fn open(file: &File, length: u64) -> Option<Self> {
        Some(Self {
            packets: open(file)?,
            ready: Vec::new(),
            start: 0,
            length,
            sought: None,
            damage: None,
        })
    }

    /// Make the next read seek.
    fn lose_place(&mut self) {
        self.ready.clear();
        self.start = self.length;
    }

    /// Get ready to decode from `at` or a little earlier.
    fn seek(&mut self, file: &File, at: u64) -> Option<()> {
        self.lose_place();
        self.sought = Some(block(at));
        let from = block(at) * BACK;
        let mut back = BACK;
        while back < from {
            if let Some(start) = self.seek_page(from - back)
                && start <= at
            {
                self.start = start;
                return Some(());
            }
            back *= 4;
        }
        if from > OPENING {
            return None;
        }
        self.packets = open(file)?;
        self.ready.clear();
        self.start = 0;
        Some(())
    }

    /// Decode the rest of the page that has `goal`, and tell where it starts.
    /// Only a page's end has a known place, so count back from it.
    fn seek_page(&mut self, goal: u64) -> Option<u64> {
        self.ready.clear();
        self.packets.seek_absgp_pg(goal).ok()?;
        while self.packets.get_last_absgp().is_none() {
            self.ready.extend(decode(&mut self.packets)?);
        }
        // The last page can end before its samples do.
        let end = self.packets.get_last_absgp()?;
        end.checked_sub(self.ready.len() as u64)
            .filter(|_| end < self.length)
    }

    /// Read from a sample onwards. What is past the end or damaged is silent.
    pub fn read(&mut self, file: &File, at: u64, to: &mut [[i16; 2]]) {
        to.fill([0; 2]);
        let known = |(place, from)| place == block(at) && at >= from;
        if at >= self.length || self.damage.is_some_and(known) {
            return;
        }
        let far = self.start + self.ready.len() as u64 + BACK;
        if (at < self.start || at > far) && self.seek(file, at).is_none() {
            self.damage = Some((block(at), 0));
            return;
        }
        let end = self.length.min(at + to.len() as u64);
        let mut damaged = false;
        while self.start + (self.ready.len() as u64) < end {
            if self.start + self.ready.len() as u64 <= at {
                self.start += self.ready.len() as u64;
                self.ready.clear();
            }
            let Some(more) = decode(&mut self.packets) else {
                damaged = true;
                break;
            };
            self.ready.extend(more);
        }
        let skip = (at - self.start) as usize;
        let wanted = self.ready.get(skip..).unwrap_or_default();
        for (to, &sample) in to.iter_mut().zip(wanted).take((end - at) as usize) {
            *to = sample;
        }
        if damaged {
            // After a seek for an earlier block, one for this block could
            // still get past the damage.
            if self.sought == Some(block(at)) {
                self.damage = Some((block(at), self.start + self.ready.len() as u64));
            }
            self.lose_place();
        }
    }
}

/// Three seconds with a tone in each channel, 440 Hz and 330 Hz.
#[cfg(test)]
pub(super) const TONE: &[u8] = include_bytes!("fixtures/tone.ogg");

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    fn file(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(bytes).unwrap();
        file
    }

    fn read(song: &mut Song, file: &File, at: u64, count: usize) -> Vec<[i16; 2]> {
        let mut samples = vec![[1; 2]; count];
        song.read(file, at, &mut samples);
        samples
    }

    #[test]
    fn a_song_decodes_to_its_tones() {
        let file = file(TONE);
        let samples = read(&mut Song::open(&file, 132_300).unwrap(), &file, 0, 132_300);
        for (channel, rising) in [(0, 440.0), (1, 330.0)] {
            // Skip the ends, where the encoder smooths the tone.
            let middle = &samples[22_050..110_250];
            let crossings = middle
                .windows(2)
                .filter(|pair| pair[0][channel] < 0 && pair[1][channel] >= 0)
                .count();
            assert!((crossings as f64 / 2.0 - rising).abs() < 2.0, "{crossings}");
        }
    }

    #[test]
    fn a_song_sounds_the_same_from_anywhere() {
        let file = file(TONE);
        let length = length(&file).unwrap();
        assert_eq!(length, 132_300);
        let whole = read(
            &mut Song::open(&file, length).unwrap(),
            &file,
            0,
            length as usize,
        );
        let mut played = Song::open(&file, length).unwrap();
        // Go backwards, so that none continues from the one before.
        for at in (0..132).rev().map(|step| step * 997) {
            let expected = &whole[at as usize..][..600];
            let mut fresh = Song::open(&file, length).unwrap();
            assert_eq!(read(&mut fresh, &file, at, 600), expected, "{at}");
            assert_eq!(read(&mut played, &file, at, 600), expected, "{at}");
        }
    }

    #[test]
    fn a_song_is_silent_past_its_end() {
        let file = file(TONE);
        let mut song = Song::open(&file, 132_300).unwrap();
        assert_eq!(read(&mut song, &file, 132_300, 4), [[0; 2]; 4]);
        assert_eq!(read(&mut song, &file, 132_298, 4)[2..], [[0; 2]; 2]);
    }

    #[test]
    fn a_damaged_part_is_silent_and_earlier_ones_still_play() {
        let good = file(TONE);
        let mut bytes = TONE.to_vec();
        let middle = bytes.len() / 2;
        bytes[middle..middle + 600].fill(0);
        let bad = file(&bytes);
        let expected = read(&mut Song::open(&good, 132_300).unwrap(), &good, 9000, 600);
        let mut song = Song::open(&bad, 132_300).unwrap();
        let whole = read(&mut song, &bad, 0, 132_300);
        assert_eq!(whole[9000..9600], expected);
        assert_eq!(whole[132_000..], [[0; 2]; 300]);
        assert_eq!(read(&mut song, &bad, 9000, 600), expected);
    }

    #[test]
    fn a_damaged_song_sounds_the_same_from_anywhere() {
        let mut bytes = TONE.to_vec();
        let middle = bytes.len() / 2;
        bytes[middle..middle + 600].fill(0);
        // Songs that share a file would move each other's place in it.
        let (bad, other) = (file(&bytes), file(&bytes));
        let mut played = Song::open(&bad, 132_300).unwrap();
        for step in (0..180).chain((0..180).rev()) {
            let at = step * 735;
            let mut fresh = Song::open(&other, 132_300).unwrap();
            let expected = read(&mut fresh, &other, at, 735);
            assert!(read(&mut played, &bad, at, 735) == expected, "{at}");
        }
    }

    #[test]
    fn other_files_are_not_songs() {
        assert_eq!(length(&file(b"")), None);
        assert_eq!(length(&file(&[0; 5000])), None);
        assert_eq!(length(&file(&TONE[..3000])), None);
    }
}
