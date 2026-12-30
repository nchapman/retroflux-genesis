//! Load synthetic guests from real files, as a frontend does.
#[path = "../../examples/profile/image.rs"]
mod image;

use retroflux_sdk::{Content, CoreError, Emulator, Load};
use retroflux_test_host::TestHost;

pub fn file(rom: &[u8]) -> tempfile::NamedTempFile {
    image::cartridge(rom).unwrap()
}

pub fn host_with<E: Emulator>(
    content: Content<'_>,
    choices: &[(&str, &str)],
) -> Result<TestHost<E>, CoreError> {
    let image;
    let load = match content {
        Content::None => Load::content(content),
        Content::Bytes(rom) => {
            image = file(rom);
            Load::path(image.path())
        }
    };
    TestHost::load(load.options(choices))
}

pub fn host<E: Emulator>(content: Content<'_>) -> Result<TestHost<E>, CoreError> {
    host_with(content, &[])
}
