//! Load synthetic guests from real files, as a frontend does.
use retroflux_sdk::{Content, CoreError, Emulator, NativeSession};
use retroflux_test_host::TestHost;
use std::io::Write;

/// Store `rom` under a name that leaves the console to its contents.
pub fn file(rom: &[u8]) -> tempfile::NamedTempFile {
    let mut file = tempfile::Builder::new().suffix(".bin").tempfile().unwrap();
    file.write_all(rom).unwrap();
    file
}

pub fn session<E: Emulator>(
    content: Content<'_>,
    choices: &[(&str, &str)],
) -> Result<NativeSession<E>, CoreError> {
    match content {
        Content::None => NativeSession::load_with_options(content, choices),
        Content::Bytes(rom) => NativeSession::load_path(file(rom).path(), choices, &[]),
    }
}

pub fn host_with<E: Emulator>(
    content: Content<'_>,
    choices: &[(&str, &str)],
) -> Result<TestHost<E>, CoreError> {
    let session = session(content, choices)?;
    // Borrow the recorders from an empty host; it has no path constructor.
    let empty = TestHost::<E>::load(Content::None)?;
    Ok(TestHost::from_session(
        session,
        empty.video,
        empty.audio,
        empty.av,
    ))
}

pub fn host<E: Emulator>(content: Content<'_>) -> Result<TestHost<E>, CoreError> {
    host_with(content, &[])
}
