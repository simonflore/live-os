// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! plughost: load one MPC VST2 plugin the way the MPC does, play a fixed chord pattern at the
//! period rate, write the audio to a WAV and report the time each process call takes.

use common::pattern::Pattern;
use common::rt;
use serde::Serialize;
use common::stats::{Report, Timings};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Instant;
use vst2::{resolve::library_path, Plugin, PluginState};

const SAMPLE_RATE: u32 = 44100;
const ANNOUNCED_BLOCK: i32 = 128;
const USAGE: &str = "usage: plughost <plugin folder or .so> [--block 64] [--seconds 20] [--voices 4] \
[--program 0] [--cpu 4|none] [--prio 70] [--free-run] [--input tone] [--channel 1] [--wav out.wav] [--report out.json]\n\
--input tone feeds an effect a 220 Hz sine at -12 dBFS (processed in place, as an effect on the MPC).\n\
--channel plays the pattern on that MIDI channel (1-16).";

struct Args {
    plugin: PathBuf,
    block: u32,
    seconds: f64,
    voices: usize,
    program: i32,
    cpu: Option<usize>,
    prio: i32,
    free_run: bool,
    wav: Option<PathBuf>,
    report: Option<PathBuf>,
    set_params: Vec<(i32, f32)>,
    /// Audio in for an effect (`--input tone`): a 220 Hz sine at -12 dBFS.
    tone: bool,
    /// The MIDI channel the pattern plays on, 0-15 (`--channel 1-16`).
    channel: u8,
}

fn parse(argv: &[String]) -> Result<Args, String> {
    let mut a = Args {
        plugin: PathBuf::new(),
        block: 64,
        seconds: 20.0,
        voices: 4,
        program: 0,
        cpu: Some(4),
        prio: 70,
        free_run: false,
        wav: None,
        report: None,
        set_params: Vec::new(),
        tone: false,
        channel: 0,
    };
    let mut plugin = None;
    let mut it = argv.iter();
    fn num<T: std::str::FromStr>(flag: &str, v: Option<&String>) -> Result<T, String> {
        let v = v.ok_or(format!("{flag} needs a value"))?;
        v.parse().map_err(|_| format!("{flag}: bad value '{v}'"))
    }
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--block" => a.block = num("--block", it.next())?,
            "--seconds" => a.seconds = num("--seconds", it.next())?,
            "--voices" => a.voices = num("--voices", it.next())?,
            "--program" => a.program = num("--program", it.next())?,
            "--prio" => a.prio = num("--prio", it.next())?,
            "--cpu" => {
                let v = it.next().ok_or("--cpu needs a value")?;
                a.cpu = if v == "none" { None } else { Some(num("--cpu", Some(v))?) };
            }
            "--free-run" => a.free_run = true,
            "--channel" => {
                let c: u8 = num("--channel", it.next())?;
                if !(1..=16).contains(&c) {
                    return Err(format!("--channel: {c} is not 1-16"));
                }
                a.channel = c - 1;
            }
            "--input" => match it.next().map(|s| s.as_str()) {
                Some("tone") => a.tone = true,
                v => return Err(format!("--input: expected 'tone', got {v:?}")),
            },
            "--wav" => a.wav = Some(it.next().ok_or("--wav needs a path")?.into()),
            "--report" => a.report = Some(it.next().ok_or("--report needs a path")?.into()),
            "--set-param" => {
                let v = it.next().ok_or("--set-param needs index=value")?;
                let (i, x) = v.split_once('=').ok_or(format!("--set-param: bad value '{v}'"))?;
                a.set_params.push((num("--set-param", Some(&i.to_string()))?, num("--set-param", Some(&x.to_string()))?));
            }
            s if s.starts_with("--") => return Err(format!("unknown flag {s}")),
            _ if plugin.is_none() => plugin = Some(PathBuf::from(arg)),
            _ => return Err(format!("unexpected argument '{arg}'")),
        }
    }
    a.plugin = plugin.ok_or("no plugin given")?;
    if a.block == 0 || a.block > ANNOUNCED_BLOCK as u32 {
        return Err(format!("--block must be 1..={ANNOUNCED_BLOCK}"));
    }
    if !(a.seconds > 0.0 && a.seconds.is_finite()) {
        return Err("--seconds must be positive".into());
    }
    Ok(a)
}

/// Sample `n` of the `--input tone` signal: 220 Hz at -12 dBFS.
fn tone_at(n: u64) -> f32 {
    let t = n as f64 / SAMPLE_RATE as f64;
    (0.25 * (2.0 * std::f64::consts::PI * 220.0 * t).sin()) as f32
}

#[derive(Serialize)]
struct Output {
    plugin: String,
    library: String,
    block: u32,
    voices: usize,
    program: i32,
    seconds: f64,
    rt: bool,
    rt_detail: rt::RtStatus,
    paced: bool,
    cpu: Option<usize>,
    /// Only real-time, paced runs give numbers that mean anything for the stage.
    trustworthy: bool,
    #[serde(flatten)]
    timings: Report,
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = match parse(&argv) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("plughost: {e}\n{USAGE}");
            return ExitCode::from(3);
        }
    };

    let fail = |what: &str, e: &dyn std::fmt::Display| {
        eprintln!("plughost: cannot {what} '{}': {e}", args.plugin.display());
        ExitCode::from(2)
    };
    let lib = match library_path(&args.plugin) {
        Ok(l) => l,
        Err(e) => return fail("find a library in", &e),
    };
    let mut plugin = match Plugin::load(&lib) {
        Ok(p) => p,
        Err(e) => return fail("load", &e),
    };
    let state = PluginState { program: args.program, chunk: None, params: args.set_params.clone() };
    if let Err(e) = plugin.open_like_mpc(SAMPLE_RATE as f32, ANNOUNCED_BLOCK, Some(&state)) {
        return fail("open", &e);
    }
    let name = plugin.name();
    // Only now: threads the plugin started while loading must not inherit FIFO and the pinning.
    let rt_status = rt::setup("plughost", args.cpu, args.prio);

    // Everything the loop touches is allocated before it starts.
    let block = args.block as usize;
    let calls = ((args.seconds * SAMPLE_RATE as f64) / block as f64).ceil() as usize;
    let mut timings = Timings::with_capacity(calls);
    let mut pattern = Pattern::new(args.voices, SAMPLE_RATE);
    let mut events = Vec::with_capacity(vst2::MAX_EVENTS);
    let (mut l, mut r) = (vec![0.0f32; block], vec![0.0f32; block]);
    let mut wav: Vec<f32> = Vec::with_capacity(if args.wav.is_some() { calls * block * 2 } else { 0 });
    let period_ns = block as u64 * 1_000_000_000 / SAMPLE_RATE as u64;

    rt::flush_to_zero();
    let t0 = rt::now_ns() + period_ns;
    for i in 0..calls {
        if !args.free_run {
            rt::sleep_until(t0 + i as u64 * block as u64 * 1_000_000_000 / SAMPLE_RATE as u64);
        }
        pattern.events_for((i * block) as u64, block as u32, &mut events);
        for e in events.iter_mut().filter(|e| (0x80..0xF0).contains(&e.data[0])) {
            e.data[0] = (e.data[0] & 0xF0) | args.channel;
        }
        if args.tone {
            for f in 0..block {
                let x = tone_at((i * block + f) as u64);
                l[f] = x;
                r[f] = x;
            }
        }
        let start = Instant::now();
        if args.tone {
            plugin.process_in_place(&events, &mut l, &mut r);
        } else {
            plugin.process(&events, &mut l, &mut r);
        }
        timings.push(start.elapsed().as_nanos() as u64);
        if args.wav.is_some() {
            for f in 0..block {
                wav.push(l[f]);
                wav.push(r[f]);
            }
        }
    }
    // Report and WAV are written before closing: unloading is where hosted plugins tend to crash.
    if let Some(path) = &args.wav {
        let spec = hound::WavSpec { channels: 2, sample_rate: SAMPLE_RATE, bits_per_sample: 32, sample_format: hound::SampleFormat::Float };
        let write = || -> Result<(), hound::Error> {
            let mut w = hound::WavWriter::create(path, spec)?;
            for s in &wav {
                w.write_sample(*s)?;
            }
            w.finalize()
        };
        if let Err(e) = write() {
            eprintln!("plughost: cannot write '{}': {e}", path.display());
        }
    }

    let warmup = (SAMPLE_RATE as usize).div_ceil(block).min(calls);
    let rt_ok = rt_status.all();
    let out = Output {
        plugin: name,
        library: lib.display().to_string(),
        block: args.block,
        voices: args.voices,
        program: args.program,
        seconds: args.seconds,
        rt: rt_ok,
        rt_detail: rt_status,
        paced: !args.free_run,
        cpu: args.cpu,
        trustworthy: rt_ok && !args.free_run,
        timings: timings.report(args.block, SAMPLE_RATE, warmup),
    };
    let text = serde_json::to_string_pretty(&out).unwrap();
    println!("{text}");
    if let Some(path) = &args.report {
        if let Err(e) = std::fs::write(path, &text) {
            eprintln!("plughost: cannot write '{}': {e}", path.display());
        }
    }
    plugin.close();
    ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(s: &str) -> Vec<String> {
        s.split(' ').map(String::from).collect()
    }

    #[test]
    fn input_tone_is_parsed_and_anything_else_refused() {
        assert!(parse(&argv("fx.so --input tone")).unwrap().tone);
        assert!(!parse(&argv("fx.so")).unwrap().tone);
        assert!(parse(&argv("fx.so --input noise")).is_err());
        assert!(parse(&argv("fx.so --input")).is_err());
    }

    #[test]
    fn a_channel_is_1_to_16() {
        assert_eq!(parse(&argv("x.so")).unwrap().channel, 0);
        assert_eq!(parse(&argv("x.so --channel 2")).unwrap().channel, 1);
        assert!(parse(&argv("x.so --channel 0")).is_err());
        assert!(parse(&argv("x.so --channel 17")).is_err());
    }

    #[test]
    fn the_tone_is_a_quiet_220_hz_sine() {
        let peak = (0..SAMPLE_RATE as u64).map(tone_at).fold(0.0f32, |m, x| m.max(x.abs()));
        assert!((peak - 0.25).abs() < 1e-3, "peak {peak}");
        // Eleven periods of 220 Hz are exactly 2205 samples: the sine is back where it started.
        assert!((tone_at(0) - tone_at(2205)).abs() < 1e-4);
    }
}
