//! Shared bench and profiler policy for the frozen, unfiltered Genesis mix.
use native_retroflux_genesis::Core;
use retroflux_sdk::{AvInfo, Content, CoreError, CoreInfo, Emulator, FrameContext, Step};
use retroflux_test_host::workload::{self, Limits, Route};

pub const DISABLED: &[(&str, &str)] = &[("retroflux_genesis_audio_filter", "disabled")];

pub fn read(input: impl std::io::Read, limits: Limits) -> Result<Vec<Route>, CoreError> {
    workload::read_with_options(input, env!("CARGO_PKG_NAME"), limits, |route| {
        route.candidate_options.is_empty()
            || (route.mode == "genesis"
                && route.candidate_options == ["retroflux_genesis_audio_filter=disabled"])
    })
}

// The pinned bench API loads a fresh emulator without overrides for both
// timing and verification. Forward the frame, storage and snapshot hooks it uses.
pub struct Unfiltered(Core);

impl Emulator for Unfiltered {
    const INFO: CoreInfo = Core::INFO;

    fn load(content: Content<'_>) -> Result<Self, CoreError> {
        Core::load_configured(content, DISABLED).map(Self)
    }

    fn av_info(&self) -> AvInfo {
        self.0.av_info()
    }

    fn run_frame(&mut self, frame: &mut FrameContext<'_>) -> Result<Step, CoreError> {
        self.0.run_frame(frame)
    }

    fn save_ram_bytes(&self) -> usize {
        self.0.save_ram_bytes()
    }

    fn init_save_ram(&self, bytes: &mut [u8]) {
        self.0.init_save_ram(bytes);
    }

    fn state_bytes(&self) -> usize {
        self.0.state_bytes()
    }

    fn serialize(&self, bytes: &mut [u8]) -> Result<(), CoreError> {
        self.0.serialize(bytes)
    }

    fn reset(&mut self) {
        self.0.reset();
    }
}
