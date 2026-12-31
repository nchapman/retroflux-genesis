//! Cue sheets and the files that they name. See the parent module for its
//! license.
use super::{AUDIO_BYTES, Disc, Extent, FRAMES, Kind, Medium, Source, Track, read_at, song};
use retroflux_disc::{CueSheet, RelativeFile};
use retroflux_sdk::CoreError;
use std::{fs::File, path::Path};

pub(super) fn open(mut descriptor: RelativeFile) -> Result<Disc, CoreError> {
    let sheet = CueSheet::parse(&descriptor.text(1 << 20)?)?;
    let (first, raw) = match sheet.tracks[0].kind.as_str() {
        "MODE1/2048" => (Kind::Mode1, false),
        "MODE1/2352" => (Kind::Mode1, true),
        "MODE2/2352" => (Kind::Mode2, true),
        "AUDIO" => (Kind::Audio, false),
        _ => return Err("the first track has an unknown kind of data".into()),
    };
    let mut files = Vec::new();
    let mut tracks: Vec<Track> = Vec::new();
    let mut extents = Vec::new();
    let mut end = 0_i32;
    for (id, spec) in sheet.files.iter().enumerate() {
        let name = file_name(&spec.name);
        let file = descriptor
            .relative(name)
            .map_err(|error| {
                std::io::Error::new(
                    error.kind(),
                    format!("can't open {name}, which the cue sheet needs: {error}"),
                )
            })?
            .file;
        let mut song = None;
        let data = match spec.format.as_str() {
            "BINARY" | "MOTOROLA" => 0,
            _ => wave_data(&file)
                .or_else(|| {
                    song = song::length(&file);
                    song.map(|_| 0)
                })
                .ok_or_else(|| format!("{name} is not in an audio format that this core plays"))?,
        };
        // GX counts whole blocks to EOF, including for WAVE. Only the first
        // file can have cooked sectors; all later tracks play as CD-DA.
        let size = if id == 0 && first == Kind::Mode1 && !raw {
            2048
        } else {
            AUDIO_BYTES as u64
        };
        let blocks = match song {
            Some(samples) => samples / u64::from(FRAMES),
            None => (file.metadata()?.len().saturating_sub(data as u64)) / size,
        };
        let blocks = i32::try_from(blocks).map_err(|_| "the CD image is too large")?;
        let mut base = end;
        let mut previous: Option<&mut Track> = None;
        for entry in sheet.tracks.iter().filter(|track| track.file == id) {
            // A virtual pause shifts the file clock *before* ending the
            // previous track. INDEX 00 instead ends it at the stored pause.
            if !entry.pregap.stored {
                base = base.saturating_add(entry.pregap.frames as i32);
            }
            if let Some(track) = previous {
                track.end = base.saturating_add(entry.index_zero.unwrap_or(entry.index_one) as i32);
            }
            end = base.saturating_add(blocks);
            tracks.push(Track {
                kind: if tracks.is_empty() {
                    first
                } else {
                    Kind::Audio
                },
                start: base.saturating_add(entry.index_one as i32),
                end,
            });
            previous = tracks.last_mut();
            extents.push(Some(Extent {
                file: id,
                offset: i64::from(base) * AUDIO_BYTES - data,
            }));
        }
        files.push(Medium { file, song });
    }
    let looped = sheet
        .remarks
        .iter()
        .any(|r| r.starts_with("LOOP") || r.starts_with("NOLOOP"));
    // GX names it after the last file. Dumps can also name it after the sheet.
    let last = sheet.files.last().map(|spec| file_name(&spec.name));
    let subcode = [last.map(Path::new), Some(&descriptor.name)]
        .into_iter()
        .flatten()
        .find_map(|path| {
            let name = path.with_extension("sub");
            Some(descriptor.relative(name.to_str()?).ok()?.file)
        });
    Ok(Disc {
        tracks,
        end,
        raw,
        looped,
        subcode,
        source: Source::files(files, extents),
    })
}

/// Sheets can hold paths from the computer that made them.
fn file_name(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or_default()
}

/// How many chunks of a WAVE file to look through for its samples.
const WAVE_CHUNKS: usize = 1000;

/// Where the samples start in a WAVE file.
pub(super) fn wave_data(file: &File) -> Option<i64> {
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
    fn wave_audio_follows_cooked_data_and_a_virtual_pause() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("game.cue");
        std::fs::write(&path, "FILE data.bin MOTOROLA\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n\
            FILE \"song 2.wav\" WAVE\nTRACK 02 AUDIO\nPREGAP 00:00:02\nINDEX 01 00:00:00\nREM NOLOOP\n").unwrap();
        std::fs::write(folder.path().join("data.bin"), vec![0; 4 * 2048]).unwrap();
        let mut wave = b"RIFF\0\0\0\0WAVEJUNK\x01\0\0\0X\0data".to_vec();
        wave.extend(2352u32.to_le_bytes());
        wave.extend([1, 2, 3, 4].repeat(588));
        std::fs::write(folder.path().join("song 2.wav"), wave).unwrap();
        let mut disc = Disc::open(File::open(&path).unwrap(), Some(&path)).unwrap();
        assert_eq!(spans(&disc), [(0, 4), (6, 7)]);
        assert_eq!(first_sample(&mut disc, 1), [0x0201, 0x0403]);
        assert!(disc.looped);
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

    #[test]
    fn a_song_plays_at_its_tracks_times() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("game.cue");
        std::fs::write(folder.path().join("data.bin"), [0; 10 * 2352]).unwrap();
        std::fs::write(folder.path().join("two.ogg"), song::TONE).unwrap();
        std::fs::write(
            &path,
            "FILE data.bin BINARY\nTRACK 01 MODE1/2352\nINDEX 01 00:00:00\n\
             FILE two.ogg OGG\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n",
        )
        .unwrap();
        let mut disc = Disc::open(File::open(&path).unwrap(), Some(&path)).unwrap();
        // Three seconds.
        assert_eq!(spans(&disc), [(0, 10), (10, 235)]);
        let mut late = [[0; 2]; 8];
        disc.read_audio(1, 200 * FRAMES, &mut late);
        assert!(late.iter().any(|sample| *sample != [0; 2]));
    }

    #[test]
    fn subcode_is_named_after_the_last_file_or_the_sheet() {
        for name in ["two.sub", "game.sub"] {
            let sheet = "FILE one.bin BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
                         FILE two.bin BINARY\nTRACK 02 AUDIO\nINDEX 01 00:00:00\n";
            let disc = disc(sheet, &[("one.bin", 2), ("two.bin", 2), (name, 1)]);
            assert_eq!(disc.read_subcode(0), Some([0; 96]), "{name}");
        }
    }
}
