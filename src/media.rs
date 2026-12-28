//! Opening an image and undoing the ways dumps are stored, from Genesis Plus
//! GX 51348f6 core/loadrom.c. See NOTICE-Genesis-Plus-GX.md.
use crate::cartridge::valid_genesis_size;
use retroflux_sdk::PathContent;
use std::{borrow::Cow, fs::File, io::Read};

/// Larger than any cartridge, so a mistaken file can't exhaust memory.
const MAX_CARTRIDGE: u64 = 16 << 20;

/// Lowercase extension of an open file, or nothing if the platform can't say.
/// The SDK checks the name but passes on only the handle.
fn extension(file: &File) -> String {
    path(file)
        .and_then(|path| Some(path.extension()?.to_str()?.to_ascii_lowercase()))
        .unwrap_or_default()
}

#[cfg(target_os = "macos")]
fn path(file: &File) -> Option<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    let path = rustix::fs::getpath(file).ok()?;
    Some(std::ffi::OsString::from_vec(path.into_bytes()).into())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn path(file: &File) -> Option<std::path::PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd())).ok()
}

#[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "android")))]
fn path(_: &File) -> Option<std::path::PathBuf> {
    None
}

/// Read a cartridge image and the extension it was stored under.
pub(crate) fn read(content: PathContent) -> Result<(Vec<u8>, String), retroflux_sdk::CoreError> {
    if content.size > MAX_CARTRIDGE {
        return Err("cartridge image is too large".into());
    }
    let extension = extension(&content.file);
    let mut bytes = Vec::with_capacity(content.size as usize);
    content.file.take(content.size).read_to_end(&mut bytes)?;
    if bytes.len() as u64 != content.size {
        return Err("cartridge image changed while loading".into());
    }
    Ok((bytes, extension))
}

/// The cartridge's own bytes, without a copier's header or byte order.
pub(crate) fn decode<'a>(image: &'a [u8], requested: &str, extension: &str) -> Cow<'a, [u8]> {
    let eight_bit = match requested {
        "auto" => matches!(extension, "sms" | "bms" | "gg" | "sg"),
        name => !matches!(name, "genesis" | "pico"),
    };
    if eight_bit {
        return strip_header(image).unwrap_or(image).into();
    }
    if extension == "mdx" && image.len() > 5 {
        return image[4..image.len() - 1].iter().map(|b| b ^ 0x40).collect();
    }
    if valid_genesis_size(image.len())
        && [0x100, 0x80100].into_iter().any(|offset| {
            image.get(offset..offset + 16).is_some_and(|header| {
                header == b"ESAGM GE ARDVI E" || header.starts_with(b"ESAGG NESESI")
            })
        })
    {
        // Some 16-bit dumps store each word low byte first.
        let mut decoded = image.to_vec();
        for word in decoded.as_chunks_mut::<2>().0 {
            word.swap(0, 1);
        }
        return decoded.into();
    }
    // Without a name or a request, an odd length is too little to go on.
    if (extension.is_empty() && requested == "auto") || image.get(0x100..0x104) == Some(b"SEGA") {
        return image.into();
    }
    match strip_header(image) {
        Some(blocks) => deinterleave(blocks).into(),
        None => image.into(),
    }
}

/// Copiers prepend 512 bytes to an image that is otherwise whole kilobytes.
fn strip_header(image: &[u8]) -> Option<&[u8]> {
    (image.len() > 512 && image.len() % 1024 == 512).then(|| &image[512..])
}

/// Super Magic Drive copiers store odd bytes, then even, of each 16 KiB.
fn deinterleave(image: &[u8]) -> Vec<u8> {
    let mut decoded = image.to_vec();
    let blocks = image.as_chunks::<0x4000>().0;
    for (from, to) in blocks.iter().zip(decoded.as_chunks_mut::<0x4000>().0) {
        let (odd, even) = from.split_at(0x2000);
        for ((word, &odd), &even) in to.as_chunks_mut::<2>().0.iter_mut().zip(odd).zip(even) {
            *word = [even, odd];
        }
    }
    decoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copier_dumps_decode_to_the_cartridge() {
        let mut rom: Vec<u8> = (0..0x8000).map(|i| (i % 251) as u8).collect();
        rom[0x100..0x104].copy_from_slice(b"SEGA");
        let mut smd = vec![0; 512];
        for block in rom.as_chunks::<0x4000>().0 {
            smd.extend(block.iter().skip(1).step_by(2));
            smd.extend(block.iter().step_by(2));
        }
        assert_eq!(decode(&smd, "auto", "smd"), rom);
        assert_eq!(decode(&rom, "auto", "smd"), rom);

        let mut mdx = vec![0; 4];
        mdx.extend(rom.iter().map(|b| b ^ 0x40));
        mdx.push(0);
        assert_eq!(decode(&mdx, "auto", "mdx"), rom);
    }

    #[test]
    fn choosing_a_sixteen_bit_system_still_restores_byte_order() {
        let mut rom = vec![0; 0x8000];
        rom[0x100..0x110].copy_from_slice(b"SEGA MEGA DRIVE ");
        let mut swapped = rom.clone();
        for word in swapped.as_chunks_mut::<2>().0 {
            word.swap(0, 1);
        }
        for system in ["genesis", "pico"] {
            assert_eq!(decode(&swapped, system, "bin"), rom, "{system}");
        }
    }

    #[test]
    fn eight_bit_dumps_lose_only_the_copier_header() {
        let mut image = vec![9; 512];
        image.extend([1; 0x4000]);
        for (requested, extension) in [("auto", "sms"), ("auto", "sg"), ("gg", "bin")] {
            assert_eq!(*decode(&image, requested, extension), [1; 0x4000]);
        }
        assert_eq!(decode(&image, "auto", ""), image);
    }
}
