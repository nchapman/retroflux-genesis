//! Shared bench and profiler policy for the frozen, unfiltered Genesis mix.
#[path = "image.rs"]
mod image;
pub use image::cartridge;
use retroflux_sdk::{CoreError, Load};
use retroflux_test_host::workload::{self, Limits, Route};

pub const DISABLED: &[(&str, &str)] = &[("retroflux_genesis_audio_filter", "disabled")];

pub fn read(input: impl std::io::Read, limits: Limits) -> Result<Vec<Route>, CoreError> {
    workload::read_with_options(input, env!("CARGO_PKG_NAME"), limits, |route| {
        route.candidate_options.is_empty()
            || (route.mode == "genesis"
                && route.candidate_options == ["retroflux_genesis_audio_filter=disabled"])
    })
}

pub fn load<'a>(file: &'a tempfile::NamedTempFile, route: &Route) -> Load<'a> {
    // `read` accepts only the frozen mix override or the core defaults.
    let options = if route.candidate_options.is_empty() {
        &[][..]
    } else {
        DISABLED
    };
    Load::path(file.path()).options(options)
}
