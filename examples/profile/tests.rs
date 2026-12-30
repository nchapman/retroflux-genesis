use super::*;
use retroflux_recording::{Recording, content_id};
use serde_json::Value;

fn options(command: &str) -> Result<Options, CoreError> {
    Options::parse(command.split_ascii_whitespace().map(str::to_owned))
}

#[test]
fn reject_invalid_commands() {
    for command in [
        "",
        "--mode",
        "--mode unknown",
        "--mode time --first 0",
        "--mode sample --repeat 0",
        "--mode sample --repeat 1001",
        "--mode time --frames 500001",
        "--mode time --first 1 --first 2",
        "--mode time --repeat 2",
        "--mode sample --other 1",
    ] {
        assert!(options(command).is_err(), "{command}");
    }
    #[cfg(not(feature = "profile"))]
    for mode in ["instrument", "summary"] {
        assert!(options(&format!("--mode {mode}")).is_err());
    }
}

struct Fixture {
    files: tempfile::TempDir,
    workload: Value,
    digest: String,
}

impl Fixture {
    fn new() -> Result<Self, CoreError> {
        let mut rom = vec![0; 8192];
        rom[0x1ff0..0x1ff8].copy_from_slice(b"TMR SEGA");
        rom[0x1fff] = 0x4a;
        // Repeatedly poll the controller into work RAM.
        rom[..7].copy_from_slice(&[0xdb, 0xdc, 0x32, 0, 0xc0, 0x18, 0xf9]);
        Self::cartridge("sms", &rom)
    }

    fn cartridge(mode: &str, rom: &[u8]) -> Result<Self, CoreError> {
        let dir = tempfile::tempdir()?;
        let cart = dir.path().join("pad.bin");
        let movie = dir.path().join("pad.rfr");
        std::fs::write(&cart, rom)?;
        let hash = content_id(Some(rom))?;
        let mut frames = [Frame::default(); 3];
        frames[2].0[0] = 1;
        let mut recording = Recording::create(&movie, hash).unwrap();
        for frame in frames {
            recording.push(frame).unwrap();
        }
        recording.publish(frames.len(), |_| Ok(())).unwrap();
        let verified = retroflux_recording::Replay::open(&movie)?;
        let workload = json!({
            "project": env!("CARGO_PKG_NAME"), "schema": "retroflux.workload.v1",
            "cases": [{
                "suite":mode, "mode":mode, "group":"acceptance", "id":"pad",
                "content":cart, "content_id":blake3::Hash::from(hash).to_string(), "zip_member":null,
                "recording":movie, "recording_checksum":blake3::Hash::from(verified.checksum()).to_string(),
                "frames": frames.len(), "encoding": verified.encoding(),
                "reference_options":{}, "candidate_options":[],
            }],
        });
        let digest = bench::run::<Core>(
            &format!("{mode}/pad"),
            Load::path(&cart),
            bench::Inputs::Replay(&frames),
        )?
        .digest;
        Ok(Self {
            files: dir,
            workload,
            digest,
        })
    }

    fn rows(&self, command: &str) -> Result<Vec<Value>, CoreError> {
        let mut output = Vec::new();
        run(
            options(command)?,
            self.workload.to_string().as_bytes(),
            &mut output,
        )?;
        assert!(output.ends_with(b"\n"));
        Ok(std::str::from_utf8(&output)?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?)
    }
}

fn genesis_rom() -> Vec<u8> {
    let mut rom = vec![0; 0x202];
    rom[..8].copy_from_slice(&[0, 0xff, 0xff, 0, 0, 0, 2, 0]);
    rom[0x100..0x110].copy_from_slice(b"SEGA GENESIS    ");
    rom[0x200..].copy_from_slice(&[0x60, 0xfe]);
    rom
}

#[cfg(feature = "profile")]
#[test]
fn lab_drilldowns_reference_emitted_series_including_idle_buckets() -> Result<(), CoreError> {
    let fixture = Fixture::cartridge("genesis", &genesis_rom())?;
    let rows = fixture.rows("--mode summary")?;
    let counts = rows[0]["counters"].as_object().unwrap();
    let links: Vec<Value> = serde_json::from_str(include_str!("drilldowns.json"))?;
    assert_eq!(links.len(), 4);
    for link in links {
        assert!(counts.contains_key(link["counter"].as_str().unwrap()));
        for group in link["groups"].as_array().unwrap() {
            let prefix = format!("dist.{}.", group.as_str().unwrap());
            assert!(counts.keys().any(|key| key.starts_with(&prefix)));
        }
    }
    assert_eq!(counts["dist.bus.access.write16"], json!([0, 0, 0]));
    Ok(())
}

#[test]
fn cartridge_workloads_apply_the_project_startup_options() -> Result<(), CoreError> {
    let project: Value = toml::from_str(include_str!("../../retroflux.toml"))?;
    for mode in ["sms", "gg", "genesis"] {
        let overrides = &project["modes"][mode]["candidate_options"];
        let choices: Vec<_> = overrides
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option.as_str().unwrap().split_once('=').unwrap())
            .collect();
        let mut rom = genesis_rom();
        if mode == "genesis" {
            rom[0x1f0] = b'E';
        } else {
            rom = vec![0; 8192];
            rom[..2].copy_from_slice(&[0x18, 0xfe]); // JR -2
            rom[0x1ff0..0x1ff8].copy_from_slice(b"TMR SEGA");
            rom[0x1fff] = if mode == "sms" { 0x3a } else { 0x5a };
        }
        let mut fixture = Fixture::cartridge(mode, &rom)?;
        fixture.workload["cases"][0]["candidate_options"] = overrides.clone();
        let mut frames = [Frame::default(); 3];
        frames[2].0[0] = 1;
        let expected = bench::run::<Core>(
            &format!("{mode}/pad"),
            Load::path(workload::cartridge(&rom)?.path()).options(&choices),
            bench::Inputs::Replay(&frames),
        )?;
        assert_ne!(fixture.digest, expected.digest, "{mode}");
        assert_eq!(
            fixture.rows("--mode time")?[0]["digest"],
            expected.digest,
            "{mode}"
        );
    }
    Ok(())
}

#[test]
fn genesis_workload_selects_the_mix_per_case() -> Result<(), CoreError> {
    let rom = genesis_rom();
    let mut fixture = Fixture::cartridge("genesis", &rom)?;
    let cases = fixture.workload["cases"].as_array_mut().unwrap();
    let mut frozen = cases[0].clone();
    frozen["id"] = json!("frozen");
    let disabled = "retroflux_genesis_audio_filter=disabled";
    frozen["candidate_options"] = json!([disabled]);
    cases.push(frozen);
    let rows = fixture.rows("--mode time --first 2")?;
    let mut frames = [Frame::default(); 3];
    frames[2].0[0] = 1;
    let expected = bench::run::<Core>(
        "genesis/frozen",
        Load::path(workload::cartridge(&rom)?.path()).options(workload::DISABLED),
        bench::Inputs::Replay(&frames),
    )?;
    assert_ne!(expected.digest, fixture.digest);
    assert_eq!(rows[0]["digest"], fixture.digest);
    assert_eq!(rows[1]["digest"], expected.digest);
    for invalid in [
        json!([disabled, disabled]),
        json!([disabled, "option=value"]),
        json!(["retroflux_genesis_audio_filter=low-pass"]),
        json!(["retroflux_genesis_region=japan", disabled]),
        json!([
            "retroflux_genesis_region=usa",
            "retroflux_genesis_sms_fm=disabled"
        ]),
    ] {
        fixture.workload["cases"][1]["candidate_options"] = invalid;
        assert!(fixture.rows("--mode time").is_err());
    }
    Ok(())
}

#[test]
fn timings_keep_case_order_and_full_replay_digest() -> Result<(), CoreError> {
    let mut fixture = Fixture::new()?;
    let cases = fixture.workload["cases"].as_array_mut().unwrap();
    let mut next = cases[0].clone();
    next["id"] = json!("another");
    cases.push(next);
    let rows = fixture.rows("--first 2 --frames 1 --mode time")?;
    assert_eq!(rows.len(), 2);
    for (row, case) in rows
        .iter()
        .zip(fixture.workload["cases"].as_array().unwrap())
    {
        assert_eq!(row["name"], format!("sms/{}", case["id"].as_str().unwrap()));
        assert_eq!(row["first"], 2);
        assert_eq!(row["content_id"], case["content_id"]);
        assert_eq!(row["recording_checksum"], case["recording_checksum"]);
        assert_eq!(row["digest"], fixture.digest);
        assert_eq!(row["ns"].as_array().unwrap().len(), 1);
        assert!(row["ns"][0].as_u64().unwrap() > 0);
        assert!(row.get("counters").is_none());
    }
    let input = format!("{}\n\n", fixture.workload);
    let mut output = Vec::new();
    assert!(run(options("--mode sample")?, input.as_bytes(), &mut output).is_err());
    assert!(output.is_empty());
    Ok(())
}

#[test]
fn rejects_wrong_routes_windows_and_unverified_files() -> Result<(), CoreError> {
    let mut fixture = Fixture::new()?;
    assert!(fixture.rows("--mode time --first 4").is_err());
    assert!(fixture.rows("--mode time --first 2 --frames 3").is_err());
    for (field, invalid) in [
        ("suite", json!("genesis")),
        ("mode", json!("gg")),
        ("group", json!("other")),
        ("candidate_options", json!(["option=value"])),
        (
            "candidate_options",
            json!(["retroflux_genesis_audio_filter=disabled"]),
        ),
        ("content_id", json!("a".repeat(64))),
        ("recording_checksum", json!("b".repeat(64))),
    ] {
        let old = std::mem::replace(&mut fixture.workload["cases"][0][field], invalid);
        assert!(fixture.rows("--mode time").is_err(), "{field}");
        fixture.workload["cases"][0][field] = old;
    }
    Ok(())
}

#[test]
fn sampler_flushes_one_handshake_and_requires_start_signal() -> Result<(), CoreError> {
    let fixture = Fixture::new()?;
    for (suffix, expected) in [
        ("", ""),
        ("\n", "READY\n"),
        ("\nx", "READY\n"),
        ("\n\n", "READY\nDONE\n"),
    ] {
        let input = format!("{}{suffix}", fixture.workload);
        let mut output = io::BufWriter::new(Vec::new());
        let result = run(
            options("--mode sample --repeat 2 --first 2")?,
            input.as_bytes(),
            &mut output,
        );
        assert_eq!(result.is_ok(), suffix == "\n\n");
        assert_eq!(output.get_ref(), expected.as_bytes());
    }
    Ok(())
}

#[cfg(feature = "profile")]
#[test]
fn both_counter_modes_exclude_preroll_and_prior_passes() -> Result<(), CoreError> {
    let fixture = Fixture::new()?;
    let all = fixture.rows("--mode instrument")?.remove(0);
    let tail = fixture.rows("--mode instrument --first 2")?.remove(0);
    assert_eq!(
        fixture.rows("--mode summary --first 2")?,
        std::slice::from_ref(&tail)
    );
    assert_eq!(tail["digest"], fixture.digest);
    assert!(tail.get("ns").is_none());
    let series = all["counters"].as_object().unwrap();
    assert!(series.values().any(|v| v[0].as_u64().unwrap() > 0));
    for (name, values) in series {
        assert_eq!(values.as_array().unwrap().len(), 3);
        assert_eq!(tail["counters"][name], json!([values[1], values[2]]));
    }
    Ok(())
}

#[test]
fn profile_loads_only_the_named_zstd_cartridge() -> Result<(), CoreError> {
    let rom = genesis_rom();
    let mut fixture = Fixture::cartridge("genesis", &rom)?;
    let path = fixture.files.path().join("pad.bin.zst");
    // Single-segment Zstandard frame with one final raw block.
    let size = u32::try_from(rom.len())?;
    let mut frame = b"\x28\xb5\x2f\xfd\xa0".to_vec();
    frame.extend(size.to_le_bytes());
    frame.extend(&((size << 3) | 1).to_le_bytes()[..3]);
    frame.extend(rom);
    std::fs::write(&path, frame)?;
    fixture.workload["cases"][0]["content"] = json!(path);
    fixture.workload["cases"][0]["zip_member"] = json!("pad.bin");
    assert_eq!(fixture.rows("--mode time")?[0]["digest"], fixture.digest);
    fixture.workload["cases"][0]["zip_member"] = json!("other.bin");
    assert!(fixture.rows("--mode time").is_err());
    Ok(())
}
