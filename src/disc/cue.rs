//! Cue sheets and the files that they name. See the parent module for its
//! license.
use super::{AUDIO_BYTES, Disc, Extent, Kind, MAX_TRACKS, Source, Track, read_at};
use retroflux_sdk::CoreError;
use std::{fs::File, io::Read as _, path::Path};

/// Longer than any real sheet.
const LARGEST: u64 = 1 << 20;

pub(super) fn open(file: &File, path: &Path) -> Result<Disc, CoreError> {
    let mut sheet = Vec::new();
    file.take(LARGEST).read_to_end(&mut sheet)?;
    let sheet = String::from_utf8_lossy(&sheet);
    let folder = path.parent().unwrap_or(Path::new(""));
    let mut layout = Layout::default();
    for line in sheet.lines() {
        layout.line(line.trim(), |name| {
            // Sheets can hold paths from the computer that made them.
            let name = name.rsplit(['/', '\\']).next().unwrap_or_default();
            open_sibling(&folder.join(name))
        })?;
    }
    Ok(layout.finish())
}

fn open_sibling(path: &Path) -> Result<File, CoreError> {
    File::open(path).map_err(|error| {
        format!(
            "can't open {}, which the cue sheet needs: {error}",
            path.display()
        )
        .into()
    })
}

/// How many chunks of a WAVE file to look through for its samples.
const WAVE_CHUNKS: usize = 1000;

/// Where the samples start in a WAVE file.
fn wave_data(file: &File) -> Option<i64> {
    let mut head = [0; 12];
    read_at(file, 0, &mut head).ok()?;
    if &head[..4] != b"RIFF" || &head[8..] != b"WAVE" {
        return None;
    }
    let mut at = 12;
    for _ in 0..WAVE_CHUNKS {
        let mut chunk = [0; 8];
        read_at(file, at, &mut chunk).ok()?;
        at += 8;
        if &chunk[..4] == b"data" {
            return Some(at);
        }
        let size = u32::from_le_bytes([chunk[4], chunk[5], chunk[6], chunk[7]]);
        at += i64::from(size) + i64::from(size % 2);
    }
    None
}

/// A name, which may be quoted, and what follows it.
fn name(rest: &str) -> (&str, &str) {
    let rest = rest.trim_start();
    if let Some(quoted) = rest.strip_prefix('"') {
        quoted.split_once('"').unwrap_or((quoted, ""))
    } else {
        rest.split_once(' ').unwrap_or((rest, ""))
    }
}

/// Minutes, seconds and blocks as blocks.
fn time(text: &str) -> Option<i32> {
    let mut parts = text.trim().splitn(3, ':').map(|n| n.trim().parse::<u8>());
    let mut part = || Some(i32::from(parts.next()?.ok()?));
    Some((part()? * 60 + part()?) * 75 + part()?)
}

/// The file that the sheet is describing.
struct Current {
    /// Where its samples or blocks start, and how many bytes there are.
    data: i64,
    bytes: i64,
    /// The disc's block for the start of the file, before any pauses.
    base: i32,
    /// Pauses so far that aren't in the file.
    pregap: i32,
}

impl Current {
    /// The disc's block for a time in the file.
    fn block(&self, at: i32) -> i32 {
        self.base.saturating_add(self.pregap).saturating_add(at)
    }
}

#[derive(Default)]
struct Layout {
    files: Vec<File>,
    current: Option<Current>,
    tracks: Vec<Track>,
    extents: Vec<Option<Extent>>,
    raw: bool,
    looped: bool,
    /// A track that has no index yet.
    kind: Option<Kind>,
    /// Whether the last track's end isn't known yet.
    open: bool,
}

impl Layout {
    fn line(
        &mut self,
        line: &str,
        open: impl FnOnce(&str) -> Result<File, CoreError>,
    ) -> Result<(), CoreError> {
        const BAD_TIME: &str = "the cue sheet has an invalid time";
        let (command, rest) = line.split_once(' ').unwrap_or((line, ""));
        match command {
            "FILE" => {
                let (name, format) = name(rest);
                self.file(open(name)?, name, format.trim())?;
            }
            "TRACK" => self.track(rest)?,
            "PREGAP" => {
                let pause = time(rest).ok_or(BAD_TIME)?;
                if let Some(current) = &mut self.current {
                    current.pregap = current.pregap.saturating_add(pause);
                }
            }
            "INDEX" => {
                let (number, at) = rest.split_once(' ').unwrap_or((rest, ""));
                let at = time(at).ok_or(BAD_TIME)?;
                match number.parse() {
                    Ok(0) => self.end_track(at),
                    Ok(1) => self.index(at)?,
                    _ => (),
                }
            }
            "REM" => self.looped |= rest.starts_with("LOOP") || rest.starts_with("NOLOOP"),
            _ => (),
        }
        Ok(())
    }

    fn file(&mut self, file: File, name: &str, format: &str) -> Result<(), CoreError> {
        let base = self.end_file();
        let data = match format {
            "BINARY" | "MOTOROLA" => 0,
            _ => wave_data(&file)
                .ok_or_else(|| format!("{name} is not in an audio format that this core plays"))?,
        };
        self.current = Some(Current {
            data,
            bytes: file.metadata()?.len() as i64 - data,
            base,
            pregap: 0,
        });
        self.files.push(file);
        Ok(())
    }

    fn track(&mut self, rest: &str) -> Result<(), CoreError> {
        if !self.tracks.is_empty() {
            self.kind = Some(Kind::Audio);
            return Ok(());
        }
        let (kind, raw) = if rest.contains("MODE1/2048") {
            (Kind::Mode1, false)
        } else if rest.contains("MODE1/2352") {
            (Kind::Mode1, true)
        } else if rest.contains("MODE2/2352") {
            (Kind::Mode2, true)
        } else if rest.contains("AUDIO") {
            (Kind::Audio, false)
        } else {
            return Err("the first track has an unknown kind of data".into());
        };
        self.kind = Some(kind);
        self.raw = raw;
        Ok(())
    }

    /// End the last track at a time in the current file, if it is still open.
    fn end_track(&mut self, at: i32) {
        if self.open
            && let (Some(track), Some(current)) = (self.tracks.last_mut(), &self.current)
        {
            track.end = current.block(at);
            self.open = false;
        }
    }

    fn index(&mut self, at: i32) -> Result<(), CoreError> {
        self.end_track(at);
        let kind = self
            .kind
            .take()
            .ok_or("the cue sheet has an index outside a track")?;
        let current = self
            .current
            .as_ref()
            .ok_or("the cue sheet has a track outside a file")?;
        if self.tracks.len() == MAX_TRACKS {
            return Err("the cue sheet has too many tracks".into());
        }
        let start = current.block(at);
        self.tracks.push(Track {
            start,
            end: start,
            kind,
        });
        self.extents.push(Some(Extent {
            file: self.files.len() - 1,
            offset: i64::from(current.block(0)) * AUDIO_BYTES - current.data,
        }));
        self.open = true;
        Ok(())
    }

    /// Close the current file. Returns the block after it.
    fn end_file(&mut self) -> i32 {
        let Some(current) = &self.current else {
            return 0;
        };
        // Only the first file can hold data.
        let data = self.tracks.first().is_some_and(|t| t.kind != Kind::Audio);
        let cooked = self.files.len() == 1 && data && !self.raw;
        let size = if cooked { 2048 } else { AUDIO_BYTES };
        let blocks = i32::try_from(current.bytes / size).unwrap_or(i32::MAX);
        let end = current.block(blocks);
        self.end_track(blocks);
        end
    }

    fn finish(mut self) -> Disc {
        let end = self.end_file();
        Disc {
            tracks: self.tracks,
            end,
            raw: self.raw,
            looped: self.looped,
            source: Source::Files {
                files: self.files,
                extents: self.extents,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// Lay out a sheet whose files have these sizes in blocks.
    fn disc(sheet: &str, sizes: &[(&str, usize)]) -> Disc {
        let folder = tempfile::tempdir().unwrap();
        for (name, blocks) in sizes {
            let mut file = File::create(folder.path().join(name)).unwrap();
            for block in 0..*blocks {
                file.write_all(&[block as u8; 2352]).unwrap();
            }
        }
        let path = folder.path().join("game.cue");
        std::fs::write(&path, sheet).unwrap();
        Disc::open(File::open(&path).unwrap(), Some(&path)).unwrap()
    }

    fn spans(disc: &Disc) -> Vec<(i32, i32)> {
        disc.tracks().iter().map(|t| (t.start, t.end)).collect()
    }

    fn first_sample(disc: &mut Disc, track: u8) -> [i16; 2] {
        let mut sample = [[0; 2]];
        let start = disc.track(track).start as u32 * super::super::FRAMES;
        disc.read_audio(track, start, &mut sample);
        sample[0]
    }

    #[test]
    fn tracks_in_their_own_files_follow_each_other() {
        let mut disc = disc(
            "FILE \"data.bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n\
             FILE \"dir\\two.bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n    \
             INDEX 01 00:00:03\r\n\
             FILE three.bin BINARY\r\n  TRACK 03 AUDIO\r\n    INDEX 01 00:00:00\r\n",
            &[("data.bin", 10), ("two.bin", 8), ("three.bin", 5)],
        );
        assert_eq!(spans(&disc), [(0, 10), (13, 18), (18, 23)]);
        assert_eq!(first_sample(&mut disc, 1), [0x0303; 2]);
        assert_eq!(first_sample(&mut disc, 2), [0; 2]);
    }

    #[test]
    fn tracks_in_one_file_share_its_times_and_pauses() {
        let mut disc = disc(
            "FILE game.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\n\
             TRACK 02 AUDIO\nPREGAP 00:00:04\nINDEX 01 00:00:10\n\
             TRACK 03 AUDIO\nINDEX 00 00:00:15\nINDEX 01 00:00:17\n",
            &[("game.bin", 20)],
        );
        assert_eq!(spans(&disc), [(0, 14), (14, 19), (21, 24)]);
        assert_eq!(first_sample(&mut disc, 1), [0x0a0a; 2]);
        assert_eq!(first_sample(&mut disc, 2), [0x1111; 2]);
    }

    #[test]
    fn a_disc_can_hold_nothing_but_audio() {
        let mut disc = disc(
            "FILE one.bin BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
             FILE two.bin BINARY\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n",
            &[("one.bin", 300), ("two.bin", 5)],
        );
        assert_eq!(spans(&disc), [(0, 300), (300, 305)]);
        assert!(disc.header().iter().all(|&byte| byte == 0));
        assert!(!disc.looped);
    }

    #[test]
    fn a_sheet_with_loops_is_told_apart() {
        let sheet = "FILE one.bin BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\nREM LOOP 12\n";
        assert!(disc(sheet, &[("one.bin", 300)]).looped);
    }

    #[test]
    fn audio_past_the_end_of_a_file_is_silent() {
        let mut disc = disc(
            "FILE data.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\n\
             FILE two.bin BINARY\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n",
            &[("data.bin", 2), ("two.bin", 3)],
        );
        let end = disc.track(1).end as u32 * super::super::FRAMES;
        let mut samples = [[1; 2]; 3];
        disc.read_audio(1, end - 2, &mut samples);
        assert_eq!(samples, [[0x0202; 2], [0x0202; 2], [0; 2]]);
    }

    #[test]
    fn a_wave_chunk_of_the_largest_size_ends_the_search() {
        let mut file = tempfile::tempfile().unwrap();
        let bytes = b"RIFF\0\0\0\0WAVELIST\xff\xff\xff\xff";
        std::io::Write::write_all(&mut file, bytes).unwrap();
        assert_eq!(wave_data(&file), None);
    }

    #[test]
    fn a_wave_file_of_nothing_but_empty_chunks_ends_the_search() {
        let mut file = tempfile::tempfile().unwrap();
        std::io::Write::write_all(&mut file, b"RIFF\0\0\0\0WAVE").unwrap();
        // It takes no space on disk, but would take hours to look through.
        file.set_len(1 << 40).unwrap();
        assert_eq!(wave_data(&file), None);
    }

    #[test]
    fn a_missing_file_is_named() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("game.cue");
        std::fs::write(&path, "FILE gone.bin BINARY\n").unwrap();
        let error = Disc::open(File::open(&path).unwrap(), Some(&path))
            .err()
            .unwrap();
        assert!(error.to_string().contains("gone.bin"), "{error}");
    }
}
