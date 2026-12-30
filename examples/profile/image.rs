use std::io::{self, Write};

/// Give a memory image a neutral extension so the core detects the console.
pub fn cartridge(rom: &[u8]) -> io::Result<tempfile::NamedTempFile> {
    let mut file = tempfile::Builder::new().suffix(".bin").tempfile()?;
    file.write_all(rom)?;
    Ok(file)
}
