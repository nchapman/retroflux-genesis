//! Audio tracks in numbered files beside a data track that has no cue sheet.
//! See the parent module for its license.
use super::{AUDIO_BYTES, Extent, Kind, MAX_TRACKS, Medium, SHORTEST, Track, cue, read_at, song};
use std::fs::File;

/// What can be between the data track's name and a number.
const SEPARATORS: [&str; 5] = ["", " ", "-", "_", " - "];
/// A block that is silent if a file starts with the pause before its track.
const PAUSE_PROBE: i64 = 100;

/// Finds a file by what follows the data track's name, without its extension.
pub(super) type Find<'a> = &'a dyn Fn(&str) -> Option<File>;

/// How a set of files is named and numbered.
#[derive(Clone, Copy)]
struct Pattern {
    separator: &'static str,
    digits: usize,
    extension: &'static str,
    /// What to add to a track's index for its number.
    first: usize,
}

impl Pattern {
    fn suffix(self, index: usize) -> String {
        let Self {
            separator,
            digits,
            extension,
            first,
        } = self;
        format!("{separator}{:0digits$}{extension}", index + first)
    }

    /// GX's order. The first audio track can be number 1 or 2.
    fn all() -> impl Iterator<Item = Self> {
        [".ogg", ".wav"].into_iter().flat_map(|extension| {
            [2, 1].into_iter().flat_map(move |digits| {
                SEPARATORS.into_iter().flat_map(move |separator| {
                    [0, 1].map(|first| Self {
                        separator,
                        digits,
                        extension,
                        first,
                    })
                })
            })
        })
    }
}

/// How long an audio file is.
struct Length {
    /// Counting one that is only partly full.
    blocks: i64,
    /// Bytes before the first sample.
    data: i64,
    song: Option<u64>,
    /// Whether it starts with the pause before its track.
    pause: bool,
}

impl Length {
    fn of(file: &File) -> Option<Self> {
        let mut sample = [[1; 2]];
        let (bytes, data, song);
        if let Some(start) = cue::wave_data(file) {
            (data, song) = (start, None);
            bytes = file.metadata().ok()?.len() as i64 - start;
            // GX doesn't allow for the header here.
            let mut raw = [1; 4];
            if read_at(file, PAUSE_PROBE * AUDIO_BYTES, &mut raw).is_ok() && raw == [0; 4] {
                sample = [[0; 2]];
            }
        } else {
            let length = song::length(file)?;
            (data, song) = (0, Some(length));
            bytes = i64::try_from(length).ok()?.checked_mul(4)?;
            let probe = (PAUSE_PROBE * AUDIO_BYTES / 4) as u64;
            if length > probe {
                song::Song::open(file, length)?.read(file, probe, &mut sample);
            }
        }
        let blocks = bytes.checked_add(AUDIO_BYTES - 1)? / AUDIO_BYTES;
        Some(Self {
            blocks,
            data,
            song,
            pause: sample == [[0; 2]] && blocks > SHORTEST.into(),
        })
        .filter(|length| length.blocks > 0)
    }
}

/// Add the audio tracks that follow a data track.
pub(super) fn add(
    find: Find<'_>,
    tracks: &mut Vec<Track>,
    files: &mut Vec<Medium>,
    extents: &mut Vec<Option<Extent>>,
) {
    let Some(pattern) = Pattern::all().find(|p| find(&p.suffix(tracks.len())).is_some()) else {
        return;
    };
    while tracks.len() < MAX_TRACKS {
        let Some(file) = find(&pattern.suffix(tracks.len())) else {
            return;
        };
        let Some(length) = Length::of(&file) else {
            return;
        };
        // There are two seconds between tracks, whether or not they are stored.
        let start = tracks.last().map_or(0, |track| track.end) + SHORTEST;
        let stored = if length.pause { SHORTEST } else { 0 };
        let Some(end) = i32::try_from(length.blocks)
            .ok()
            .and_then(|blocks| start.checked_add(blocks - stored))
        else {
            return;
        };
        tracks.push(Track {
            start,
            end,
            kind: Kind::Audio,
        });
        extents.push(Some(Extent {
            file: files.len(),
            offset: i64::from(start - stored) * AUDIO_BYTES - length.data,
        }));
        files.push(Medium {
            file,
            song: length.song,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::Disc;
    use super::*;
    use std::path::Path;

    /// A disc of 200 blocks with these files beside it.
    fn disc(files: &[(&str, &[u8])]) -> Disc {
        let folder = tempfile::tempdir().unwrap();
        let mut data = vec![0; 200 * 2048];
        data[..14].copy_from_slice(b"SEGADISCSYSTEM");
        for (name, bytes) in [("game.iso", &data[..])].iter().chain(files) {
            std::fs::write(folder.path().join(name), bytes).unwrap();
        }
        let path = folder.path().join("game.iso");
        Disc::open(File::open(&path).unwrap(), Some(Path::new(&path))).unwrap()
    }

    /// `silent` blocks and then `loud` ones, all samples 7.
    fn wave(silent: usize, loud: usize) -> Vec<u8> {
        let mut bytes = b"RIFF\0\0\0\0WAVEdata\0\0\0\0".to_vec();
        bytes.resize(bytes.len() + silent * 2352, 0);
        bytes.extend([7, 0].repeat(loud * 1176));
        bytes
    }

    fn spans(disc: &Disc) -> Vec<(i32, i32)> {
        disc.tracks().iter().map(|t| (t.start, t.end)).collect()
    }

    fn sample(disc: &mut Disc, track: u8, block: i32) -> [i16; 2] {
        let mut sample = [[1; 2]];
        disc.read_audio(track, block as u32 * super::super::FRAMES, &mut sample);
        sample[0]
    }

    #[test]
    fn numbered_files_become_tracks_in_order() {
        let (two, three) = (wave(0, 20), wave(0, 30));
        for names in [
            ["game02.wav", "game03.wav"],
            ["game 01.wav", "game 02.wav"],
            ["game-2.wav", "game-3.wav"],
            ["game - 1.wav", "game - 2.wav"],
        ] {
            let mut disc = disc(&[(names[0], &two), (names[1], &three)]);
            // Two seconds are between tracks.
            assert_eq!(
                spans(&disc),
                [(0, 200), (350, 370), (520, 550)],
                "{names:?}"
            );
            assert_eq!(sample(&mut disc, 2, 520), [7; 2]);
        }
    }

    #[test]
    fn tracks_stop_at_a_missing_number_or_another_format() {
        let one = wave(0, 20);
        let disc_with =
            |third: &str, bytes: &[u8]| spans(&disc(&[("game02.wav", &one), (third, bytes)])).len();
        assert_eq!(disc_with("game04.wav", &one), 2);
        assert_eq!(disc_with("game03.wav", b"not audio"), 2);
    }

    #[test]
    fn a_pause_at_the_start_of_a_file_comes_before_its_track() {
        let mut disc = disc(&[("game02.wav", &wave(150, 20))]);
        assert_eq!(spans(&disc)[1], (350, 370));
        assert_eq!(sample(&mut disc, 1, 349), [0; 2]);
        assert_eq!(sample(&mut disc, 1, 350), [7; 2]);
    }

    #[test]
    fn a_song_without_a_pause_starts_with_its_track() {
        let mut disc = disc(&[("game02.ogg", song::TONE)]);
        assert_eq!(spans(&disc)[1], (350, 350 + 225));
        assert_ne!(sample(&mut disc, 1, 450), [0; 2]);
    }

    #[test]
    fn subcode_is_found_beside_the_disc() {
        let subcode: Vec<u8> = (0..2).flat_map(|block| [block + 1; 96]).collect();
        let disc = disc(&[("game.sub", &subcode)]);
        assert_eq!(disc.read_subcode(1), Some([2; 96]));
        assert_eq!(disc.read_subcode(2), Some([0; 96]));
    }
}
