//! Shared bench and profiler startup settings for frozen cartridge workloads.
#[path = "image.rs"]
mod image;
pub use image::cartridge;
use retroflux_sdk::{CoreError, Load};
use retroflux_test_host::workload::{self, Limits, Route};

type Choices = &'static [(&'static str, &'static str)];
const USA: (&str, &str) = ("retroflux_genesis_region", "usa");
const FILTER_OFF: (&str, &str) = ("retroflux_genesis_audio_filter", "disabled");
pub const DISABLED: Choices = &[FILTER_OFF];

fn choices(route: &Route) -> Option<Choices> {
    // Older exports used defaults or just the unfiltered Genesis mix.
    if route.candidate_options.is_empty() {
        return Some(&[]);
    }
    let expected: Choices = match route.mode.as_str() {
        "sms" => &[USA, ("retroflux_genesis_sms_fm", "disabled")],
        "gg" => &[USA],
        "genesis" if route.candidate_options.len() == 1 => DISABLED,
        "genesis" => &[USA, FILTER_OFF],
        _ => return None,
    };
    route
        .candidate_options
        .iter()
        .map(|option| option.split_once('='))
        .eq(expected.iter().copied().map(Some))
        .then_some(expected)
}

pub fn read(input: impl std::io::Read, limits: Limits) -> Result<Vec<Route>, CoreError> {
    workload::read_with_options(input, env!("CARGO_PKG_NAME"), limits, |route| {
        choices(route).is_some()
    })
}

pub fn load<'a>(file: &'a tempfile::NamedTempFile, route: &Route) -> Result<Load<'a>, CoreError> {
    let options = choices(route).ok_or("unsupported workload candidate options")?;
    Ok(Load::path(file.path()).options(options))
}
