//! Compressed CD images. See the parent module for its license.
use super::{Disc, Kind, LIMIT, Source, Track};
use retroflux_disc::{Chd, FRAME_BYTES};
use retroflux_sdk::CoreError;
use std::fs::File;

pub(super) fn open(file: File) -> Result<Disc, CoreError> {
    let mut image = Chd::from_reader(file)?;
    if u64::from(image.header().frames) * FRAME_BYTES as u64
        > LIMIT as u64 * FRAME_BYTES as u64 + (1 << 20)
    {
        return Err("the CHD image is too large for a CD".into());
    }
    let mut tracks = Vec::new();
    let mut offsets = Vec::new();
    let mut end = 0;
    let mut raw = false;
    for entry in image.tracks() {
        if !matches!(&entry.tag, b"CHTR" | b"CHT2") {
            return Err("the CHD image is not of a CD".into());
        }
        let first = tracks.is_empty();
        let kind = match entry.kind.as_str() {
            "MODE1_RAW" | "MODE1/2352" if first => {
                raw = true;
                Kind::Mode1
            }
            "MODE1" | "MODE1/2048" if first => Kind::Mode1,
            "MODE2_RAW" | "MODE2/2352" if first => {
                raw = true;
                Kind::Mode2
            }
            "AUDIO" => Kind::Audio,
            _ => return Err("the CHD image has tracks that a Sega CD can't use".into()),
        };
        // GX puts the first INDEX 01 at LBA zero. Subsequent pauses count
        // on the drive clock even when they don't occupy image frames.
        let start = if first {
            0
        } else {
            end + entry.pregap.frames as i32
        };
        end = start + entry.sectors() as i32;
        tracks.push(Track { start, end, kind });
        offsets.push(entry.data_start() as i32 - start);
        end += entry.postgap.frames as i32;
    }
    // The first sector identifies the disc and selects the BIOS. Don't use
    // the drive's blank-block fallback to identify a damaged image.
    image.frame(image.tracks()[0].data_start())?;
    Ok(Disc {
        tracks,
        end,
        raw,
        looped: false,
        subcode: None,
        source: Source::Chd {
            hunks: Box::new(image),
            offsets,
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// Standalone uncompressed v5 image with a frame number in each channel.
    fn image(descriptions: &[&str], frames: usize) -> File {
        let hunk = 8 * FRAME_BYTES;
        let count = frames.div_ceil(8);
        let mut bytes = vec![0; (count + 1) * hunk];
        bytes[..8].copy_from_slice(b"MComprHD");
        for (at, value) in [(8, 124), (12, 5), (56, hunk), (60, FRAME_BYTES)] {
            bytes[at..at + 4].copy_from_slice(&(value as u32).to_be_bytes());
        }
        let mut meta = 124 + count * 4;
        for (at, value) in [(32, frames * FRAME_BYTES), (40, 124), (48, meta)] {
            bytes[at..at + 8].copy_from_slice(&(value as u64).to_be_bytes());
        }
        for index in 0..count {
            let at = 124 + index * 4;
            bytes[at..at + 4].copy_from_slice(&((index + 1) as u32).to_be_bytes());
        }
        for (i, text) in descriptions.iter().enumerate() {
            let next = meta + 16 + text.len();
            bytes[meta..meta + 4].copy_from_slice(b"CHT2");
            bytes[meta + 4..meta + 8].copy_from_slice(&(text.len() as u32).to_be_bytes());
            if i + 1 < descriptions.len() {
                bytes[meta + 8..meta + 16].copy_from_slice(&(next as u64).to_be_bytes());
            }
            bytes[meta + 16..next].copy_from_slice(text.as_bytes());
            meta = next;
        }
        for (i, frame) in bytes[hunk..]
            .as_chunks_mut::<FRAME_BYTES>()
            .0
            .iter_mut()
            .enumerate()
        {
            for sample in frame.as_chunks_mut::<2>().0 {
                sample.copy_from_slice(&(i as u16).to_be_bytes());
            }
        }
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(&bytes).unwrap();
        file
    }

    #[test]
    fn pauses_count_whether_or_not_they_are_stored() {
        let file = image(
            &[
                "TRACK:1 TYPE:MODE1_RAW SUBTYPE:NONE FRAMES:301",
                "TRACK:2 TYPE:AUDIO SUBTYPE:NONE FRAMES:100 PREGAP:150 PGTYPE:MODE1 PGSUB:RW POSTGAP:0",
                "TRACK:3 TYPE:AUDIO SUBTYPE:NONE FRAMES:250 PREGAP:150 PGTYPE:VAUDIO PGSUB:RW POSTGAP:2",
            ],
            656,
        );
        let mut disc = Disc::open(file, None).unwrap();
        let spans: Vec<_> = disc.tracks.iter().map(|t| (t.start, t.end)).collect();
        assert_eq!(spans, [(0, 301), (451, 551), (701, 801)]);
        assert_eq!(disc.end, 803);
        assert!(disc.raw);
        let mut samples = [[0; 2]; 2];
        disc.read_audio(1, 451 * super::super::FRAMES, &mut samples);
        assert_eq!(samples[0], [304; 2]);
        disc.read_audio(2, 703 * super::super::FRAMES - 1, &mut samples);
        assert_eq!(samples, [[555; 2], [556; 2]]);
    }

    #[test]
    fn stored_first_pause_precedes_the_header_and_bad_blocks_are_blank() {
        let mut disc = open(image(
            &["TRACK:1 TYPE:MODE1 FRAMES:8 PREGAP:2 PGTYPE:VMODE1"],
            8,
        ))
        .unwrap();
        assert_eq!(disc.track(0).start, 0);
        assert_eq!(disc.end, 6);
        assert_eq!(&disc.header()[..2], &[0, 2]);
        let mut data = [1; 2048];
        disc.read_data(6, None, &mut data);
        assert_eq!(data, [0; 2048]);
    }

    #[test]
    fn impossible_sizes_are_refused_before_allocating() {
        let file = image(&["TRACK:1 TYPE:MODE1 FRAMES:8"], 8);
        file.set_len(128).unwrap();
        assert!(open(file).is_err());
        for (at, value) in [(32, 1u64 << 60), (56, u64::MAX)] {
            let mut file = image(&["TRACK:1 TYPE:MODE1 FRAMES:8"], 8);
            std::io::Seek::seek(&mut file, std::io::SeekFrom::Start(at)).unwrap();
            file.write_all(&value.to_be_bytes()).unwrap();
            assert!(open(file).is_err());
        }
    }

    #[test]
    fn only_the_first_track_can_be_data() {
        let data = "TRACK:1 TYPE:MODE1 FRAMES:8";
        assert!(open(image(&["TRACK:1 TYPE:MODE3 FRAMES:8"], 8)).is_err());
        assert!(open(image(&[data, "TRACK:2 TYPE:MODE1 FRAMES:8"], 16)).is_err());
        assert!(open(image(&[data, "TRACK:2 TYPE:AUDIO FRAMES:-9"], 16)).is_err());
    }
}
