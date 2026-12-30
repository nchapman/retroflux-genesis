//! Native Lab workload profiler. Implements the CLI and sampling protocol of
//! Nick Chapman's retroflux-snes/examples/profile.rs (0bbe1f6, GPL-2.0-only).
//! Supply a verified workload on stdin and select --mode time|instrument|summary|sample.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Write};
use std::ops::Range;

#[path = "profile/workload.rs"]
mod workload;

use native_retroflux_genesis::Core;
use retroflux_sdk::{CoreError, Load};
use retroflux_test_host::profile as worker;
use retroflux_test_host::{
    CountingHost, TestHost, bench,
    conformance::Frame,
    workload::{Limits, Route},
};
use serde_json::json;

const LIMITS: Limits = Limits {
    max_json: 256 << 10,
    max_file: 64 << 20,
    max_content: 4 << 20,
    max_frames: 500_000,
};

enum Mode {
    Time,
    #[cfg(feature = "profile")]
    Counters,
    Sample(usize),
}

struct Options {
    mode: Mode,
    first: usize,
    frames: Option<usize>,
}

fn count(value: String) -> Result<usize, CoreError> {
    let n = value.parse::<u64>()?;
    if !(1..=LIMITS.max_frames).contains(&n) {
        return Err("profile count outside frame budget".into());
    }
    Ok(n as usize)
}

impl Options {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, CoreError> {
        let mut flags = BTreeMap::new();
        while let Some(key) = args.next() {
            if flags
                .insert(key, args.next().ok_or("missing profile option value")?)
                .is_some()
            {
                return Err("duplicate profile option".into());
            }
        }
        let first = flags.remove("--first").map(count).transpose()?.unwrap_or(1);
        let frames = flags.remove("--frames").map(count).transpose()?;
        let repeat = flags
            .remove("--repeat")
            .map(count)
            .transpose()?
            .unwrap_or(1);
        let mode = match flags.remove("--mode").as_deref() {
            Some("sample") => Mode::Sample(worker::repeats(repeat)?),
            _ if repeat != 1 => return Err("only sampling can repeat a window".into()),
            Some("time") => Mode::Time,
            // Genesis has no separate per-opcode series.
            #[cfg(feature = "profile")]
            Some("instrument" | "summary") => Mode::Counters,
            #[cfg(not(feature = "profile"))]
            Some("instrument" | "summary") => {
                return Err("counters require --features profile".into());
            }
            _ => return Err("expected --mode time|instrument|summary|sample".into()),
        };
        if !flags.is_empty() {
            return Err("unknown profile option".into());
        }
        Ok(Self {
            mode,
            first,
            frames,
        })
    }

    fn range(&self, total: usize) -> Result<Range<usize>, CoreError> {
        worker::window(self.first, self.frames, total)
    }

    fn routes(&self, input: &mut impl BufRead) -> Result<Vec<Route>, CoreError> {
        let routes = if matches!(self.mode, Mode::Sample(_)) {
            let line = worker::workload_line(input, LIMITS.max_json)?;
            let routes = workload::read(&line[..], LIMITS)?;
            if routes.len() != 1 {
                return Err("sampling needs a single case".into());
            }
            routes
        } else {
            workload::read(input, LIMITS)?
        };
        for route in &routes {
            if route.group != "acceptance"
                || route.suite != route.mode
                || !matches!(route.mode.as_str(), "sms" | "gg" | "genesis")
            {
                return Err("unexpected acceptance suite or mode".into());
            }
            self.range(route.frames as usize)?;
        }
        Ok(routes)
    }
}

type Replay = CountingHost<Core>;

fn preroll(load: Load<'_>, prefix: &[Frame]) -> Result<Replay, CoreError> {
    let mut replay = TestHost::load_counting(load)?;
    worker::advance(&mut replay, prefix)?;
    Ok(replay)
}

// Lab filters stacks by this symbol. Keep setup and preroll outside.
#[inline(never)]
fn profile_window(replay: &mut Replay, window: &[Frame]) -> Result<(), CoreError> {
    std::hint::black_box(worker::advance(replay, window))
}

fn run(options: Options, mut input: impl BufRead, mut output: impl Write) -> Result<(), CoreError> {
    for route in options.routes(&mut input)? {
        let (rom, script) = route.load_member(retroflux_libretro::read_archive_member_exact)?;
        let file = workload::cartridge(&rom)?;
        let load = workload::load(&file, &route);
        let range = options.range(script.len())?;
        let prefix = &script[..range.start];
        let window = &script[range.clone()];
        let mut replay = preroll(load, prefix)?;
        let name = format!("{}/{}", route.suite, route.id);
        let mut row = json!({
            "name": name, "first": options.first,
            "content_id": route.content_id, "recording_checksum": route.recording_checksum,
        });
        match options.mode {
            Mode::Sample(repeat) => {
                let mut first = Some(replay);
                return worker::sample(input, output, repeat, range.end, |_| {
                    let mut replay = match first.take() {
                        Some(replay) => replay,
                        None => preroll(load, prefix)?,
                    };
                    profile_window(&mut replay, window)
                });
            }
            Mode::Time => row["ns"] = worker::timings(&mut replay, window)?.into(),
            #[cfg(feature = "profile")]
            Mode::Counters => {
                use native_retroflux_genesis::profile;
                profile::reset();
                let series = worker::counters(&mut replay, window, 8 << 20, |session, host| {
                    Ok((session.step(host)?, profile::take()))
                })?;
                row["counters"] = serde_json::to_value(series)?;
            }
        }
        drop(replay);
        row["digest"] = bench::replay_digest::<Core>(&name, load, &script)?.into();
        serde_json::to_writer(&mut output, &row)?;
        writeln!(output)?;
    }
    Ok(())
}

fn main() -> Result<(), CoreError> {
    run(
        Options::parse(
            std::env::args_os()
                .skip(1)
                .map(|s| s.to_string_lossy().into_owned()),
        )?,
        io::stdin().lock(),
        io::stdout().lock(),
    )
}

#[cfg(test)]
#[path = "profile/tests.rs"]
mod tests;
