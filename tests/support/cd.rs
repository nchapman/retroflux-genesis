//! Synthetic Sega CD files shared by native and ABI tests.
use std::path::{Path, PathBuf};

/// A BIOS that writes `name` to work RAM, then the first byte of the backup
/// cartridge, which it replaces with $5A.
pub fn bios(name: u8) -> Vec<u8> {
    let mut rom = vec![0; 0x20000];
    rom[..8].copy_from_slice(&[0, 0xff, 0x10, 0, 0, 0, 2, 0]);
    let code = [
        0x13fc,
        u16::from(name),
        0xff,
        0, // MOVE.B #name,$FF0000
        0x13f9,
        0x60,
        1,
        0xff,
        1, // MOVE.B $600001,$FF0001
        0x13fc,
        1,
        0x70,
        1, // MOVE.B #1,$700001 allows writes
        0x13fc,
        0x5a,
        0x60,
        1,      // MOVE.B #$5A,$600001
        0x60fe, // BRA to self
    ];
    for (to, word) in rom[0x200..].chunks_mut(2).zip(code) {
        to.copy_from_slice(&u16::to_be_bytes(word));
    }
    rom
}

/// Write a disc with one data track and return its cue sheet.
pub fn disc(folder: &Path, name: &str, region: u8) -> PathBuf {
    let mut data = vec![0; 300 * 2048];
    data[..14].copy_from_slice(b"SEGADISCSYSTEM");
    data[0x20b] = region;
    std::fs::write(folder.join(format!("{name}.bin")), data).unwrap();
    let sheet = folder.join(format!("{name}.cue"));
    let text =
        format!("FILE \"{name}.bin\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n");
    std::fs::write(&sheet, text).unwrap();
    sheet
}

/// Two discs of different lengths, then one that is missing.
pub fn set(folder: &Path) -> PathBuf {
    disc(folder, "one", 0);
    disc(folder, "two", 0);
    let two = std::fs::OpenOptions::new()
        .write(true)
        .open(folder.join("two.bin"))
        .unwrap();
    two.set_len(400 * 2048).unwrap();
    let list = folder.join("game.m3u");
    std::fs::write(&list, "one.cue\ntwo.cue\nthree.cue\n").unwrap();
    list
}
