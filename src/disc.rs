//! CD images, laid out as GX 51348f6 core/cd_hw/cdd.c does.
//! Copyright (C) 2012–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
//!
//! GX can also play Ogg audio and find audio files without a cue sheet, which
//! this can't.
mod chd;
mod cue;

use chd::Hunks;
use retroflux_sdk::CoreError;
use std::{
    fs::File,
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
};

/// Stereo samples in a block.
pub(crate) const FRAMES: u32 = 588;
const AUDIO_BYTES: i64 = 2352;
/// Sync pattern and address at the start of a raw block.
const RAW_HEADER: usize = 16;
const SYNC: [u8; 12] = *b"\0\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\0";
/// The most blocks and tracks that a disc can have.
const LIMIT: i32 = 99 * 60 * 75;
const MAX_TRACKS: usize = 99;
/// The BIOS needs at least two seconds of data.
const SHORTEST: i32 = 150;
/// How much of the first track describes the game.
pub(crate) const HEADER: usize = 0x210;

/// As in the header of a data block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kind {
    Audio = 0,
    Mode1 = 1,
    Mode2 = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Track {
    pub start: i32,
    pub end: i32,
    pub kind: Kind,
}

/// Where a track's bytes are in one of the image's files. A block is at its
/// size times its number, less the offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Extent {
    file: usize,
    offset: i64,
}

enum Source {
    Chd {
        hunks: Box<Hunks>,
        /// What to add to a block number in each track.
        offsets: Vec<i32>,
    },
    Files {
        files: Vec<File>,
        /// Nothing for a track that is missing from the image.
        extents: Vec<Option<Extent>>,
    },
}

pub(crate) struct Disc {
    tracks: Vec<Track>,
    end: i32,
    /// Whether data blocks are stored whole rather than as 2048 bytes.
    raw: bool,
    /// Whether its cue sheet has loops, for a flash cartridge to play
    /// without a Sega CD.
    pub looped: bool,
    source: Source,
}

fn read_at(mut file: &File, at: i64, to: &mut [u8]) -> std::io::Result<()> {
    let at = u64::try_from(at).map_err(|_| std::io::ErrorKind::UnexpectedEof)?;
    file.seek(SeekFrom::Start(at))?;
    file.read_exact(to)
}

/// Whether a file is a disc. Some cartridges share an extension with them.
fn recognise(mut file: &File, extension: &str) -> Result<bool, CoreError> {
    if matches!(extension, "cue" | "chd" | "iso") {
        return Ok(true);
    }
    let mut head = Vec::new();
    file.seek(SeekFrom::Start(0))?;
    file.take(16).read_to_end(&mut head)?;
    file.seek(SeekFrom::Start(0))?;
    Ok([&b"MComprHD"[..], b"SEGADISCSYSTEM", &SYNC]
        .iter()
        .any(|magic| head.starts_with(magic)))
}

/// The first disc of a playlist.
fn first_disc(list: &File, path: Option<&Path>) -> Result<PathBuf, CoreError> {
    let folder = path
        .and_then(Path::parent)
        .ok_or("can't tell where the playlist is on this platform")?;
    let mut lines = String::new();
    list.take(1 << 16).read_to_string(&mut lines)?;
    lines
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| folder.join(line))
        .ok_or_else(|| "the playlist is empty".into())
}

impl Disc {
    /// The disc with a cartridge's name and one of these extensions, if there
    /// is one that works. The cartridge can start without it.
    pub fn beside(cartridge: &Path, extensions: &[&str]) -> Option<Self> {
        extensions.iter().find_map(|extension| {
            let path = cartridge.with_extension(extension);
            let file = File::open(&path).ok()?;
            Self::load(&file, Some(&path), extension).ok()?
        })
    }

    /// Open a file, if it is a disc. `path` is where it is, for the files
    /// beside it.
    pub fn load(
        file: &File,
        path: Option<&Path>,
        extension: &str,
    ) -> Result<Option<Self>, CoreError> {
        if extension == "m3u" {
            let path = first_disc(file, path)?;
            let file = File::open(&path)
                .map_err(|error| format!("can't open {}: {error}", path.display()))?;
            return Self::open(file, Some(&path)).map(Some);
        }
        if !recognise(file, extension)? {
            return Ok(None);
        }
        Self::open(file.try_clone()?, path).map(Some)
    }

    fn open(file: File, path: Option<&Path>) -> Result<Self, CoreError> {
        let mut magic = [0; 16];
        let sheet = path.filter(|path| has_extension(path, "cue"));
        let disc = if let Some(path) = sheet {
            cue::open(&file, path)?
        } else {
            read_at(&file, 0, &mut magic).map_err(|_| "the CD image is too short")?;
            if magic.starts_with(b"MComprHD") {
                chd::open(file)?
            } else {
                Self::open_data(file, magic, path)?
            }
        };
        let ordered = disc
            .tracks
            .iter()
            .try_fold(0, |end, t| {
                (t.start >= end && t.end >= t.start).then_some(t.end)
            })
            .is_some_and(|end| end <= disc.end);
        if !ordered || disc.tracks.is_empty() || disc.end > LIMIT {
            return Err("the CD image has an impossible track layout".into());
        }
        Ok(disc)
    }

    /// Open a lone data track, preferring a cue sheet of the same name.
    fn open_data(file: File, magic: [u8; 16], path: Option<&Path>) -> Result<Self, CoreError> {
        let (kind, raw) = match magic {
            m if m.starts_with(b"SEGADISCSYSTEM") => (Kind::Mode1, false),
            m if m.starts_with(&SYNC) && m[15] == 1 => (Kind::Mode1, true),
            m if m.starts_with(&SYNC) && m[15] == 2 => (Kind::Mode2, true),
            _ => return Err("this is not a Sega CD image".into()),
        };
        if let Some(sheet) = path.map(|path| path.with_extension("cue"))
            && let Ok(list) = File::open(&sheet)
        {
            return cue::open(&list, &sheet);
        }
        let blocks = file.metadata()?.len() / if raw { 2352 } else { 2048 };
        let end = i32::try_from(blocks)
            .map_err(|_| "the CD image is too large")?
            .max(SHORTEST);
        let mut tracks = vec![Track {
            start: 0,
            end,
            kind,
        }];
        // Games play audio tracks without checking for them, so give them
        // silent ones of the shortest length.
        while kind == Kind::Mode1
            && tracks.len() < MAX_TRACKS
            && tracks[tracks.len() - 1].end < 56 * 60 * 75
        {
            let start = tracks[tracks.len() - 1].end + SHORTEST;
            tracks.push(Track {
                start,
                end: start + SHORTEST,
                kind: Kind::Audio,
            });
        }
        let mut extents = vec![None; tracks.len()];
        extents[0] = Some(Extent { file: 0, offset: 0 });
        Ok(Self {
            end: tracks[tracks.len() - 1].end,
            tracks,
            raw,
            looped: false,
            source: Source::Files {
                files: vec![file],
                extents,
            },
        })
    }

    /// What an empty drive has.
    pub fn none() -> Self {
        Self {
            tracks: Vec::new(),
            end: 0,
            raw: false,
            looped: false,
            source: Source::Files {
                files: Vec::new(),
                extents: Vec::new(),
            },
        }
    }

    pub fn is_none(&self) -> bool {
        self.tracks.is_empty()
    }

    /// A disc with one empty data track.
    #[cfg(test)]
    pub fn blank() -> Self {
        Self {
            tracks: vec![Track {
                start: 0,
                end: SHORTEST,
                kind: Kind::Mode1,
            }],
            end: SHORTEST,
            raw: false,
            looped: false,
            source: Source::Files {
                files: Vec::new(),
                extents: vec![None],
            },
        }
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    /// A track by index, or the space after the last one.
    pub fn track(&self, index: u8) -> Track {
        self.tracks
            .get(usize::from(index))
            .copied()
            .unwrap_or(Track {
                start: self.end,
                end: self.end,
                kind: Kind::Audio,
            })
    }

    /// Where the last track ends.
    pub fn end(&self) -> i32 {
        self.end
    }

    /// The start of the game's own data, if it has any.
    pub fn header(&mut self) -> Vec<u8> {
        let mut header = vec![0; HEADER];
        if self.track(0).kind != Kind::Audio {
            self.block_bytes(0, if self.raw { RAW_HEADER } else { 0 }, &mut header);
        }
        header
    }

    /// Read part of a block in the first track. A bad block is blank.
    fn block_bytes(&mut self, block: u32, skip: usize, to: &mut [u8]) {
        let read = match &mut self.source {
            Source::Chd { hunks, offsets } => hunks
                .block(i64::from(block) + i64::from(offsets[0]))
                .and_then(|bytes| bytes.get(skip..skip + to.len()))
                .map(|bytes| to.copy_from_slice(bytes))
                .is_some(),
            Source::Files { files, extents } => {
                extents.first().copied().flatten().is_some_and(|extent| {
                    let size = if self.raw { 2352 } else { 2048 };
                    let at = i64::from(block) * size + skip as i64;
                    read_at(&files[extent.file], at, to).is_ok()
                })
            }
        };
        if !read {
            to.fill(0);
        }
    }

    /// Read a data block's contents. A caller that wants its subheader gets
    /// the longer kind of block, which has one.
    pub fn read_data(&mut self, block: u32, subheader: Option<&mut [u8; 4]>, to: &mut [u8]) {
        if !self.raw {
            let (data, rest) = to.split_at_mut(2048);
            self.block_bytes(block, 0, data);
            rest.fill(0);
        } else if let Some(subheader) = subheader {
            // It is stored twice.
            self.block_bytes(block, RAW_HEADER + 4, subheader);
            self.block_bytes(block, RAW_HEADER + 8, to);
        } else {
            self.block_bytes(block, RAW_HEADER, to);
        }
    }

    /// Read audio starting at a sample, counted from the start of the disc.
    pub fn read_audio(&mut self, track: u8, sample: u32, to: &mut [[i16; 2]]) {
        let track = usize::from(track);
        match &mut self.source {
            Source::Chd { hunks, offsets } => {
                let mut sample = sample;
                let mut to = to;
                while !to.is_empty() {
                    let skip = (sample % FRAMES) as usize;
                    let count = to.len().min(FRAMES as usize - skip);
                    let (now, later) = to.split_at_mut(count);
                    let block = i64::from(sample / FRAMES) + i64::from(offsets[track]);
                    let bytes = hunks.block(block);
                    decode_audio(
                        bytes.and_then(|b| b.get(4 * skip..4 * (skip + count))),
                        i16::from_be_bytes,
                        now,
                    );
                    sample += count as u32;
                    to = later;
                }
            }
            Source::Files { files, extents } => {
                // A file may end partway through. The rest is silent.
                let mut bytes = Vec::with_capacity(4 * to.len());
                if let Some(extent) = extents[track]
                    && let Ok(at) = u64::try_from(i64::from(sample) * 4 - extent.offset)
                {
                    let mut file = &files[extent.file];
                    let read = file
                        .seek(SeekFrom::Start(at))
                        .and_then(|_| file.take(4 * to.len() as u64).read_to_end(&mut bytes));
                    if read.is_err() {
                        bytes.clear();
                    }
                }
                bytes.resize(4 * to.len(), 0);
                decode_audio(Some(&bytes), i16::from_le_bytes, to);
            }
        }
    }
}

fn decode_audio(bytes: Option<&[u8]>, word: fn([u8; 2]) -> i16, to: &mut [[i16; 2]]) {
    let Some(bytes) = bytes else {
        to.fill([0; 2]);
        return;
    };
    for (sample, bytes) in to.iter_mut().zip(bytes.as_chunks::<4>().0) {
        *sample = [word([bytes[0], bytes[1]]), word([bytes[2], bytes[3]])];
    }
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}
