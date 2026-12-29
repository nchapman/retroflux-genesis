//! Compressed CD images. See the parent module for its license.
use super::{Disc, Kind, MAX_TRACKS, Source, Track};
use chd::{Chd, metadata::MetadataTag as _};
use retroflux_sdk::CoreError;
use std::{
    fs::File,
    panic::{AssertUnwindSafe, catch_unwind},
};

/// A raw block and its subchannel data.
const BLOCK: usize = 2352 + 96;
/// Tracks are padded to a multiple of this many blocks.
const PADDING: i32 = 4;
/// Far more than the eight blocks that images use.
const LARGEST_HUNK: usize = 1 << 20;

/// The image, with the last part of it to be decompressed.
pub(super) struct Hunks {
    image: Chd<File>,
    hunk: Option<u32>,
    bytes: Vec<u8>,
    compressed: Vec<u8>,
}

impl Hunks {
    pub fn block(&mut self, block: i64) -> Option<&[u8]> {
        let blocks = (self.bytes.len() / BLOCK) as i64;
        let hunk = u32::try_from(block.div_euclid(blocks)).ok()?;
        if self.hunk != Some(hunk) {
            // A damaged image must not take the frontend down with it.
            let read = catch_unwind(AssertUnwindSafe(|| {
                self.image
                    .hunk(hunk)?
                    .read_hunk_in(&mut self.compressed, &mut self.bytes)
            }));
            self.hunk = matches!(read, Ok(Ok(_))).then_some(hunk);
            self.hunk?;
        }
        let at = block.rem_euclid(blocks) as usize * BLOCK;
        self.bytes.get(at..at + BLOCK)
    }
}

/// A `NAME:value` field of a track's description.
fn field<'a>(description: &'a str, name: &str) -> Option<&'a str> {
    description
        .split_ascii_whitespace()
        .find_map(|field| field.strip_prefix(name)?.strip_prefix(':'))
}

fn number(description: &str, name: &str) -> Option<i32> {
    field(description, name)?
        .parse()
        .ok()
        .filter(|n| (0..=super::LIMIT).contains(n))
}

#[derive(Default)]
struct Layout {
    tracks: Vec<Track>,
    offsets: Vec<i32>,
    end: i32,
    raw: bool,
    /// Blocks stored so far.
    stored: i32,
}

impl Layout {
    fn add(&mut self, description: &str) -> Option<()> {
        let first = self.tracks.is_empty();
        let kind = match field(description, "TYPE")? {
            "MODE1_RAW" | "MODE1/2352" if first => {
                self.raw = true;
                Kind::Mode1
            }
            "MODE1" | "MODE1/2048" if first => Kind::Mode1,
            "MODE2_RAW" | "MODE2/2352" if first => {
                self.raw = true;
                Kind::Mode2
            }
            "AUDIO" => Kind::Audio,
            _ => return None,
        };
        let blocks = number(description, "FRAMES")?;
        let mut pregap = number(description, "PREGAP").unwrap_or(0);
        let start = if first { 0 } else { self.end + pregap };
        // Unless its type says so, the pause isn't in the image.
        if !field(description, "PGTYPE").is_some_and(|kind| kind.starts_with('V')) {
            pregap = 0;
        }
        let end = start + blocks - pregap;
        self.offsets.push(self.stored + pregap - start);
        self.tracks.push(Track { start, end, kind });
        self.end = end + number(description, "POSTGAP").unwrap_or(0);
        self.stored += (blocks + PADDING - 1) / PADDING * PADDING;
        (self.end <= super::LIMIT).then_some(())
    }
}

pub(super) fn open(file: File) -> Result<Disc, CoreError> {
    match catch_unwind(AssertUnwindSafe(|| open_image(file))) {
        Ok(disc) => disc,
        Err(_) => Err("the CHD image is damaged".into()),
    }
}

/// Whether a header's sizes suit a CD and its own file. The crate allocates
/// by them before anything else checks them.
fn plausible(file: &File) -> std::io::Result<bool> {
    let mut head = [0; 64];
    super::read_at(file, 0, &mut head)?;
    let long = |at: usize| u32::from_be_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]);
    let wide = |at| u64::from(long(at)) << 32 | u64::from(long(at + 4));
    let length = file.metadata()?.len();
    let largest = super::LIMIT as u64 * BLOCK as u64 + LARGEST_HUNK as u64;
    Ok(match long(12) {
        3 | 4 => u64::from(long(24)) * 16 <= length && wide(28) <= largest,
        5 => {
            let mut map = [0; 4];
            super::read_at(file, i64::try_from(wide(40)).unwrap_or(-1), &mut map)?;
            // The map starts with its length only if it is compressed.
            let compressed = long(16) != 0;
            wide(32) <= largest
                && long(56) as usize >= BLOCK
                && long(56) as usize <= LARGEST_HUNK
                && (!compressed || u64::from(u32::from_be_bytes(map)) <= length)
        }
        _ => false,
    })
}

fn open_image(file: File) -> Result<Disc, CoreError> {
    if !plausible(&file)? {
        return Err("the CHD image is damaged or is not of a CD".into());
    }
    let mut image = Chd::open(file, None)?;
    let size = image.header().hunk_size() as usize;
    if size == 0 || size > LARGEST_HUNK || !size.is_multiple_of(BLOCK) {
        return Err("the CHD image is not of a CD".into());
    }
    let entries: Vec<_> = image
        .metadata_refs()
        .take(4 * MAX_TRACKS)
        .collect::<Result<_, _>>()?;
    let mut layout = Layout::default();
    for entry in entries {
        if !matches!(&entry.metatag().to_be_bytes(), b"CHTR" | b"CHT2") {
            continue;
        }
        let value = entry.read(image.inner())?.value;
        let text = String::from_utf8_lossy(&value);
        if layout.tracks.len() == MAX_TRACKS || layout.add(text.trim_end_matches('\0')).is_none() {
            return Err("the CHD image has tracks that a Sega CD can't use".into());
        }
    }
    let disc = Disc {
        tracks: layout.tracks,
        end: layout.end,
        raw: layout.raw,
        looped: false,
        source: Source::Chd {
            hunks: Box::new(Hunks {
                image,
                hunk: None,
                bytes: vec![0; size],
                compressed: Vec::new(),
            }),
            offsets: layout.offsets,
        },
    };
    if disc.tracks.is_empty() {
        return Err("the CHD image has no tracks".into());
    }
    Ok(disc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pauses_count_whether_or_not_they_are_stored() {
        let mut layout = Layout::default();
        for description in [
            "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:301",
            "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:100 PREGAP:150 PGTYPE:MODE1 PGSUB:RW POSTGAP:0",
            "TRACK:3 TYPE:AUDIO SUBTYPE:NONE FRAMES:250 PREGAP:150 PGTYPE:VAUDIO PGSUB:RW POSTGAP:2",
        ] {
            layout.add(description).unwrap();
        }
        let spans: Vec<_> = layout.tracks.iter().map(|t| (t.start, t.end)).collect();
        assert_eq!(spans, [(0, 301), (451, 551), (701, 801)]);
        // The second and third tracks are stored after 304 and 404 blocks.
        assert_eq!(layout.offsets, [0, 304 - 451, 404 + 150 - 701]);
        assert_eq!(layout.end, 803);
        assert!(layout.raw);
    }

    #[test]
    fn impossible_sizes_are_refused_before_allocating() {
        let header = |size: u64, hunk: u32, map: u32| {
            let mut bytes = vec![0; 128];
            bytes[..8].copy_from_slice(b"MComprHD");
            bytes[12..16].copy_from_slice(&5_u32.to_be_bytes());
            bytes[16..20].copy_from_slice(b"cdlz");
            bytes[32..40].copy_from_slice(&size.to_be_bytes());
            bytes[40..48].copy_from_slice(&124_u64.to_be_bytes());
            bytes[56..60].copy_from_slice(&hunk.to_be_bytes());
            bytes[124..].copy_from_slice(&map.to_be_bytes());
            let mut file = tempfile::tempfile().unwrap();
            std::io::Write::write_all(&mut file, &bytes).unwrap();
            plausible(&file).unwrap()
        };
        let (disc, hunk) = (300_000 * BLOCK as u64, 8 * BLOCK as u32);
        assert!(header(disc, hunk, 100));
        assert!(!header(1 << 60, hunk, 100));
        assert!(!header(disc, 1, 100));
        assert!(!header(disc, hunk, u32::MAX));
    }

    #[test]
    fn only_the_first_track_can_be_data() {
        let mut layout = Layout::default();
        assert!(layout.add("TRACK:1 TYPE:MODE3 FRAMES:9").is_none());
        assert!(layout.add("TRACK:1 TYPE:MODE1 FRAMES:9").is_some());
        assert!(layout.add("TRACK:2 TYPE:MODE1 FRAMES:9").is_none());
        assert!(layout.add("TRACK:2 TYPE:AUDIO FRAMES:-9").is_none());
    }
}
