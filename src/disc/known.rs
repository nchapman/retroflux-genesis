//! Track lengths for games that rely on them, for images that lost their
//! audio. See the parent module for its license.
use super::{HEADER, Kind, Track};

/// Where a game's header has its serial number.
const SERIAL: usize = 0x180;

/// Serial numbers, and how many blocks each track has, with the pause before
/// the next one.
const GAMES: [(&str, &[i32]); 7] = [
    // Snatcher
    (
        "T-95035",
        &[
            56014, 495, 10120, 20555, 1580, 5417, 12502, 16090, 6553, 9681, 8148, 20228, 8622,
            6142, 5858, 1287, 7424, 3535, 31697, 2485, 31380,
        ],
    ),
    // Lunar: The Silver Star
    (
        "T-127015",
        &[
            5422, 1057, 7932, 5401, 6380, 6592, 5862, 5937, 5478, 5870, 6673, 6613, 6429, 4996,
            4977, 5657, 3720, 5892, 3140, 3263, 6351, 5187, 3249, 1464, 1596, 1750, 1751, 6599,
            4578, 5205, 1550, 1827, 2328, 1346, 1569, 1613, 7199, 4928, 1656, 2549, 1875, 3901,
            1850, 2399, 2028, 1724, 4889, 14551, 1184, 2132, 685, 3167,
        ],
    ),
    // Shadow of the Beast II
    (
        "T-113045",
        &[
            10226, 70054, 11100, 12532, 12444, 11923, 10059, 10167, 10138, 13792, 11637, 2547,
            2521, 3856, 900,
        ],
    ),
    // Dungeon Explorer
    (
        "T-143025",
        &[
            2250, 22950, 16350, 24900, 13875, 19950, 13800, 15375, 17400, 17100, 3325, 6825, 25275,
        ],
    ),
    // Final Fight CD (USA, Europe)
    (
        "MK-4410",
        &[
            11994, 9742, 10136, 9685, 9553, 14588, 9430, 8721, 9975, 9764, 9704, 12796, 585, 754,
            951, 624, 9047, 1068, 817, 9191, 1024, 14562, 10320, 8627, 3795, 3047,
        ],
    ),
    // Final Fight CD (Japan)
    (
        "G-6013",
        &[
            11994, 9752, 10119, 9690, 9567, 14575, 9431, 8731, 9965, 9763, 9716, 12791, 579, 751,
            958, 630, 9050, 1052, 825, 9193, 1026, 14553, 9834, 10542, 1699, 1792, 1781, 3783,
            3052,
        ],
    ),
    // Sewer Shark (USA) (REV1) has no audio tracks.
    ("T-06201-01", &[]),
];

/// The tracks of the game with this header, given its data track.
pub(super) fn tracks(header: &[u8; HEADER], data: Track) -> Option<Vec<Track>> {
    let text = header[SERIAL..].split(|&byte| byte == 0).next()?;
    let (_, lengths) = GAMES.iter().find(|(serial, _)| {
        text.windows(serial.len())
            .any(|part| part == serial.as_bytes())
    })?;
    if lengths.is_empty() {
        return Some(vec![data]);
    }
    let mut end = 0;
    let tracks = lengths.iter().enumerate().map(|(index, length)| {
        let start = end;
        end += length;
        Track {
            start,
            end,
            kind: if index == 0 { data.kind } else { Kind::Audio },
        }
    });
    Some(tracks.collect())
}

#[cfg(test)]
mod tests {
    use super::super::Disc;
    use std::fs;

    /// How many tracks a data track with this serial number gets, and the end
    /// of the first and last ones.
    fn layout(serial: &str, others: &[&str]) -> (usize, i32, i32) {
        let folder = tempfile::tempdir().unwrap();
        let mut data = vec![0; 200 * 2048];
        data[..14].copy_from_slice(b"SEGADISCSYSTEM");
        data[0x180..][..serial.len()].copy_from_slice(serial.as_bytes());
        let path = folder.path().join("game.iso");
        fs::write(&path, data).unwrap();
        for name in others {
            let mut wave = b"RIFF\0\0\0\0WAVEdata\0\0\0\0".to_vec();
            wave.resize(wave.len() + 20 * 2352, 7);
            fs::write(folder.path().join(name), wave).unwrap();
        }
        let disc = Disc::open(fs::File::open(&path).unwrap(), Some(&path)).unwrap();
        let tracks = disc.tracks();
        (tracks.len(), tracks[0].end, tracks[tracks.len() - 1].end)
    }

    #[test]
    fn games_that_rely_on_track_lengths_get_them() {
        assert_eq!(layout("GM T-95035 -00", &[]), (21, 56014, 265_813));
        assert_eq!(layout("GM MK-4410 -00", &[]).0, 26);
        assert_eq!(layout("GM G-6013  -00", &[]).0, 29);
        assert_eq!(layout("GM T-06201-01", &[]), (1, 200, 200), "Sewer Shark");
        assert_eq!(layout("GM T-00000 -00", &[]).0, 99, "another game");
    }

    #[test]
    fn audio_files_come_before_known_lengths() {
        assert_eq!(layout("GM T-95035 -00", &["game02.wav"]), (2, 200, 370));
    }
}
