//! CD images, laid out as GX 51348f6 core/cd_hw/cdd.c does.
//! Copyright (C) 2012–2026 Eke-Eke (Genesis Plus GX).
//! See NOTICE-Genesis-Plus-GX.md and LICENSE-Genesis-Plus-GX.txt.
mod chd;
mod cue;
mod known;
mod loose;
mod shelf;
mod song;

use retroflux_disc::{Chd, RelativeFile};
use retroflux_sdk::CoreError;
pub(crate) use shelf::Shelf;
use song::Song;
use std::{
    fs::File,
    io::{Read as _, Seek as _, SeekFrom},
    path::{Path, PathBuf},
};

/// Stereo samples in a block.
pub(crate) const FRAMES: u32 = 588;
/// Bytes of subcode in a block.
pub(crate) const SUBCODE: usize = 96;
const AUDIO_BYTES: i64 = 2352;
/// Sync pattern and address at the start of a raw block.
const RAW_HEADER: usize = 16;
const SYNC: [u8; 12] = *b"\0\xff\xff\xff\xff\xff\xff\xff\xff\xff\xff\0";
/// The most blocks and tracks that a disc can have.
const LIMIT: i32 = 99 * 60 * 75;
const MAX_TRACKS: usize = 99;
const MAX_DISCS: usize = 99;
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
/// size times its number, less the offset. In a song, that counts the bytes
/// that it decodes to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Extent {
    file: usize,
    offset: i64,
}

enum Source {
    Chd {
        hunks: Box<Chd>,
        /// What to add to a block number in each track.
        offsets: Vec<i32>,
    },
    Files {
        files: Vec<Medium>,
        /// Nothing for a track that is missing from the image.
        extents: Vec<Option<Extent>>,
        /// The song that is playing, and which file it is.
        song: Option<(usize, Box<Song>)>,
    },
}

/// A file with some of a disc's tracks.
struct Medium {
    file: File,
    /// The samples in an Ogg song.
    song: Option<u64>,
}

impl Source {
    fn files(files: Vec<Medium>, extents: Vec<Option<Extent>>) -> Self {
        Self::Files {
            files,
            extents,
            song: None,
        }
    }
}

pub(crate) struct Disc {
    tracks: Vec<Track>,
    end: i32,
    /// Whether data blocks are stored whole rather than as 2048 bytes.
    raw: bool,
    /// Whether its cue sheet has loops, for a flash cartridge to play
    /// without a Sega CD.
    pub looped: bool,
    /// The channels P to W of each block, for a disc with CD graphics.
    subcode: Option<File>,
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

fn magic(file: &File) -> Result<[u8; 16], CoreError> {
    let mut magic = [0; 16];
    read_at(file, 0, &mut magic).map_err(|_| "the CD image is too short")?;
    Ok(magic)
}

impl Disc {
    /// The disc with a cartridge's name and one of these extensions, if there
    /// is one that works. The cartridge can start without it.
    pub fn beside(cartridge: &Path, extensions: &[&str]) -> Option<(Self, Shelf)> {
        extensions.iter().find_map(|extension| {
            let path = cartridge.with_extension(extension);
            let file = File::open(&path).ok()?;
            Self::load(&file, Some(&path), extension, &path).ok()?
        })
    }

    /// Open a file, if it is a disc or a list of them, and tell where to find
    /// the others. `path` is where it is, for the files beside it.
    pub fn load(
        file: &File,
        path: Option<&Path>,
        extension: &str,
        source: &Path,
    ) -> Result<Option<(Self, Shelf)>, CoreError> {
        let shelf = if extension == "m3u" {
            Shelf::listed(file, source)?
        } else if recognise(file, extension)? {
            Shelf::one(file, path, source)?
        } else {
            return Ok(None);
        };
        Ok(Some((shelf.open(0)?, shelf)))
    }

    fn open_relative(image: RelativeFile) -> Result<Self, CoreError> {
        if has_extension(&image.name, "cue") {
            return cue::open(image)?.validate();
        }
        let magic = magic(&image.file)?;
        if magic.starts_with(b"MComprHD") {
            return chd::open(image.file)?.validate();
        }
        let beside = |suffix: &str| {
            let name = beside(&image.name, suffix)?;
            Some(image.relative(name.to_str()?).ok()?.file)
        };
        let sheet = image.name.with_extension("cue");
        let companion = sheet.to_str().and_then(|name| image.relative(name).ok());
        Self::open_data(image.file.try_clone()?, magic, companion, &beside)?.validate()
    }

    fn open(file: File, path: Option<&Path>) -> Result<Self, CoreError> {
        if let Some(path) = path.filter(|path| has_extension(path, "cue")) {
            return cue::open(RelativeFile::verify(file, path)?)?.validate();
        }
        let magic = magic(&file)?;
        if magic.starts_with(b"MComprHD") {
            return chd::open(file)?.validate();
        }
        let companion = path
            .map(|path| path.with_extension("cue"))
            .and_then(|path| File::open(&path).ok().map(|file| (file, path)))
            .map(|(file, path)| RelativeFile::verify(file, &path))
            .transpose()?;
        let beside = |suffix: &str| {
            let path = beside(path?, suffix)?;
            let file = File::open(&path).ok()?;
            Some(RelativeFile::verify(file, &path).ok()?.file)
        };
        Self::open_data(file, magic, companion, &beside)?.validate()
    }

    fn validate(self) -> Result<Self, CoreError> {
        let ordered = self
            .tracks
            .iter()
            .try_fold(0, |end, t| {
                (t.start >= end && t.end >= t.start).then_some(t.end)
            })
            .is_some_and(|end| end <= self.end);
        if !ordered || self.tracks.is_empty() || self.end > LIMIT {
            return Err("the CD image has an impossible track layout".into());
        }
        Ok(self)
    }

    /// Open a lone data track, preferring a cue sheet of the same name.
    fn open_data(
        file: File,
        magic: [u8; 16],
        companion: Option<RelativeFile>,
        find: loose::Find<'_>,
    ) -> Result<Self, CoreError> {
        let (kind, raw) = match magic {
            m if m.starts_with(b"SEGADISCSYSTEM") => (Kind::Mode1, false),
            m if m.starts_with(&SYNC) && m[15] == 1 => (Kind::Mode1, true),
            m if m.starts_with(&SYNC) && m[15] == 2 => (Kind::Mode2, true),
            _ => return Err("this is not a Sega CD image".into()),
        };
        if let Some(sheet) = companion {
            return cue::open(sheet);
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
        let mut files = vec![Medium { file, song: None }];
        let mut extents = vec![Some(Extent { file: 0, offset: 0 })];
        loose::add(find, &mut tracks, &mut files, &mut extents);
        if kind == Kind::Mode1 && tracks.len() == 1 {
            let mut header = [0; HEADER];
            let skip = if raw { RAW_HEADER } else { 0 };
            // A track too short for a header isn't one of the known games.
            let _ = read_at(&files[0].file, skip as i64, &mut header);
            tracks = known::tracks(&header, tracks[0]).unwrap_or_else(|| silent(tracks[0]));
        }
        extents.resize(tracks.len(), None);
        Ok(Self {
            end: tracks[tracks.len() - 1].end,
            tracks,
            raw,
            looped: false,
            subcode: find(".sub"),
            source: Source::files(files, extents),
        })
    }

    /// What an empty drive has.
    pub fn none() -> Self {
        Self {
            tracks: Vec::new(),
            end: 0,
            raw: false,
            looped: false,
            subcode: None,
            source: Source::files(Vec::new(), Vec::new()),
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
            subcode: None,
            source: Source::files(Vec::new(), vec![None]),
        }
    }

    #[cfg(test)]
    pub fn lengthen(&mut self, blocks: i32) {
        self.end += blocks;
    }

    /// A blank one with a subcode file.
    #[cfg(test)]
    pub fn with_subcode(subcode: &[u8]) -> Self {
        use std::io::Write as _;
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(subcode).unwrap();
        Self {
            subcode: Some(file),
            ..Self::blank()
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
            Source::Chd { hunks, offsets } => block
                .checked_add_signed(offsets[0])
                .and_then(|frame| hunks.frame(frame).ok())
                .and_then(|bytes| bytes.get(skip..skip + to.len()))
                .map(|bytes| to.copy_from_slice(bytes))
                .is_some(),
            Source::Files { files, extents, .. } => {
                extents.first().copied().flatten().is_some_and(|extent| {
                    let size = if self.raw { 2352 } else { 2048 };
                    let at = i64::from(block) * size + skip as i64;
                    read_at(&files[extent.file].file, at, to).is_ok()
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
                    let bytes = (sample / FRAMES)
                        .checked_add_signed(offsets[track])
                        .and_then(|frame| hunks.frame(frame).ok());
                    decode_audio(
                        bytes.and_then(|b| b.get(4 * skip..4 * (skip + count))),
                        i16::from_be_bytes,
                        now,
                    );
                    sample += count as u32;
                    to = later;
                }
            }
            Source::Files {
                files,
                extents,
                song,
            } => {
                let Some(extent) = extents[track] else {
                    to.fill([0; 2]);
                    return;
                };
                let medium = &files[extent.file];
                let at = u64::try_from(i64::from(sample) * 4 - extent.offset).ok();
                match (medium.song, at) {
                    (Some(length), Some(at)) => {
                        play_song(song, extent.file, medium, length, at / 4, to);
                    }
                    (None, Some(at)) => read_samples(&medium.file, at, to),
                    (_, None) => to.fill([0; 2]),
                }
            }
        }
    }

    /// Read the subcode that goes with a block: 12 bytes for each of the
    /// channels P to W. What is missing is blank. Nothing if the image has
    /// none at all.
    pub fn read_subcode(&self, block: i32) -> Option<[u8; SUBCODE]> {
        let file = self.subcode.as_ref()?;
        let mut channels = [0; SUBCODE];
        if read_at(file, i64::from(block) * SUBCODE as i64, &mut channels).is_err() {
            channels.fill(0);
        }
        Some(channels)
    }
}

/// Read uncompressed samples. A file may end partway through. The rest is
/// silent.
fn read_samples(mut file: &File, at: u64, to: &mut [[i16; 2]]) {
    let mut bytes = Vec::with_capacity(4 * to.len());
    let read = file
        .seek(SeekFrom::Start(at))
        .and_then(|_| file.take(4 * to.len() as u64).read_to_end(&mut bytes));
    if read.is_err() {
        bytes.clear();
    }
    bytes.resize(4 * to.len(), 0);
    decode_audio(Some(&bytes), i16::from_le_bytes, to);
}

/// Only the playing song stays open, since each takes a lot of memory.
fn play_song(
    playing: &mut Option<(usize, Box<Song>)>,
    id: usize,
    medium: &Medium,
    length: u64,
    at: u64,
    to: &mut [[i16; 2]],
) {
    if playing.as_ref().is_none_or(|(open, _)| *open != id) {
        *playing = Song::open(&medium.file, length).map(|song| (id, Box::new(song)));
    }
    match playing {
        Some((_, song)) => song.read(&medium.file, at, to),
        None => to.fill([0; 2]),
    }
}

/// Games play audio tracks without checking for them, so give them silent ones
/// of the shortest length.
fn silent(data: Track) -> Vec<Track> {
    let mut tracks = vec![data];
    let mut end = data.end;
    while tracks.len() < MAX_TRACKS && end < 56 * 60 * 75 {
        let start = end + SHORTEST;
        end = start + SHORTEST;
        tracks.push(Track {
            start,
            end,
            kind: Kind::Audio,
        });
    }
    tracks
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

/// The path with `suffix` in place of its extension.
fn beside(path: &Path, suffix: &str) -> Option<PathBuf> {
    let mut name = path.file_stem()?.to_os_string();
    name.push(suffix);
    Some(path.with_file_name(name))
}

fn has_extension(path: &Path, extension: &str) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(extension))
}
