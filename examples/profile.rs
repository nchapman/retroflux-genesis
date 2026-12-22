//! Native Lab workload profiler. Implements the CLI and sampling protocol of
//! Nick Chapman's retroflux-snes/examples/profile.rs (0bbe1f6, GPL-2.0-only).
//! Supply a verified workload on stdin and select --mode time|instrument|summary|sample.

use std::collections::BTreeMap;
use std::io::{self, BufRead, Read, Write};
use std::ops::Range;
use std::time::Instant;

#[path = "profile/workload.rs"]
mod workload;

use native_retroflux_genesis::Core;
use retroflux_core::{Host, Session};
use retroflux_sdk::{Content, CoreError, NativeSession, Step};
use retroflux_test_host::{
    AudioCount, LatestAv, VideoCount, bench,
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
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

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
            Some("sample") => Mode::Sample(repeat),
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
        let start = self.first - 1;
        let end = self.frames.map_or(total, |n| start + n);
        if start >= end || end > total {
            return Err("requested window outside recorded frames".into());
        }
        Ok(start..end)
    }

    fn routes(&self, input: &mut impl BufRead) -> Result<Vec<Route>, CoreError> {
        let routes = if matches!(self.mode, Mode::Sample(_)) {
            // Leave stdin open for the sampler's start signal.
            let mut line = Vec::new();
            input
                .take(LIMITS.max_json + 1)
                .read_until(b'\n', &mut line)?;
            if line.pop() != Some(b'\n') {
                return Err("sampling needs one bounded newline-terminated workload".into());
            }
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

struct Replay {
    core: NativeSession<Core>,
    video: VideoCount,
    audio: AudioCount,
    av: LatestAv,
}

impl Replay {
    fn preroll(
        content: Content<'_>,
        prefix: &[Frame],
        choices: &[(&str, &str)],
    ) -> Result<Self, CoreError> {
        let mut replay = Self {
            core: NativeSession::load_with_options(content, choices)?,
            video: VideoCount::default(),
            audio: AudioCount::default(),
            av: LatestAv::default(),
        };
        for &frame in prefix {
            replay.step::<false>(frame)?;
        }
        Ok(replay)
    }

    fn step<const TIME: bool>(&mut self, mut frame: Frame) -> Result<u64, CoreError> {
        // Match the pinned test host's bench::run timing boundary and sinks.
        let mut host = std::hint::black_box(Host {
            input: &mut frame,
            video: &mut self.video,
            audio: &mut self.audio,
            av: &mut self.av,
        });
        let clock = TIME.then(Instant::now);
        let status = self.core.step(&mut host)?;
        let elapsed = clock.map(|start| start.elapsed().as_nanos());
        if status != Step::Continue {
            return Err("core stopped during replay".into());
        }
        match elapsed {
            None => Ok(0),
            Some(ns) if ns <= u128::from(MAX_SAFE_INTEGER) => Ok(ns.max(1) as u64),
            _ => Err("unsafe JSON step duration".into()),
        }
    }

    #[cfg(feature = "profile")]
    fn counters(&mut self, frames: &[Frame]) -> Result<serde_json::Value, CoreError> {
        use native_retroflux_genesis::profile;
        let mut series = BTreeMap::new();
        profile::reset();
        for &frame in frames {
            self.step::<false>(frame)?;
            let counts = profile::take();
            if counts.len().saturating_mul(frames.len()) > 8 << 20 {
                return Err("counter capture too large; shorten --frames".into());
            }
            for (key, value) in counts {
                if value > MAX_SAFE_INTEGER {
                    return Err("unsafe JSON counter value".into());
                }
                series
                    .entry(key)
                    .or_insert_with(|| Vec::with_capacity(frames.len()))
                    .push(value);
            }
        }
        Ok(serde_json::to_value(series)?)
    }
}

// profile_sample.py filters stacks by this symbol. Keep setup and preroll outside.
#[inline(never)]
fn profile_window(replay: &mut Replay, window: &[Frame]) -> Result<(), CoreError> {
    for &frame in window {
        replay.step::<false>(frame)?;
    }
    Ok(())
}

fn run(options: Options, mut input: impl BufRead, mut output: impl Write) -> Result<(), CoreError> {
    for route in options.routes(&mut input)? {
        let (rom, script) = route.load(|path| retroflux_libretro::read_zip_member(path, &[]))?;
        let content = Content::Bytes(&rom);
        let range = options.range(script.len())?;
        let prefix = &script[..range.start];
        let window = &script[range];
        let choices = if route.candidate_options.is_empty() {
            &[][..]
        } else {
            workload::DISABLED
        };
        let mut replay = Replay::preroll(content, prefix, choices)?;
        let name = format!("{}/{}", route.suite, route.id);
        let mut row = json!({
            "name": name, "first": options.first,
            "content_id": route.content_id, "recording_checksum": route.recording_checksum,
        });
        match options.mode {
            Mode::Sample(repeat) => {
                output.write_all(b"READY\n")?;
                output.flush()?;
                let mut signal = [0];
                input.read_exact(&mut signal)?;
                if signal != *b"\n" {
                    return Err("sampler must send a newline".into());
                }
                for pass in 0..repeat {
                    if pass != 0 {
                        drop(replay);
                        replay = Replay::preroll(content, prefix, choices)?;
                    }
                    profile_window(&mut replay, window)?;
                }
                output.write_all(b"DONE\n")?;
                output.flush()?;
                return Ok(());
            }
            Mode::Time => {
                let times = window
                    .iter()
                    .map(|&frame| replay.step::<true>(frame))
                    .collect::<Result<Vec<_>, _>>()?;
                row["ns"] = times.into();
            }
            #[cfg(feature = "profile")]
            Mode::Counters => row["counters"] = replay.counters(window)?,
        }
        drop(replay);
        row["digest"] = if choices.is_empty() {
            bench::replay_digest::<Core>(&name, content, &script)?
        } else {
            bench::replay_digest::<workload::Unfiltered>(&name, content, &script)?
        }
        .into();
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
