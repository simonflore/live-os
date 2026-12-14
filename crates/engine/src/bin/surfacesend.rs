// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! surfacesend: plays a script of writes to the surface ports, for mapping the LEDs with someone
//! watching. It sends the app's start-up set and then its heartbeat every 4 s on the Public port,
//! like `engined --surface-out`, and logs each `mark` with the seconds since the start.
//!
//! Script lines: `pub <hex>...` or `priv <hex>...` (one write to hw:1,0,0 or hw:1,0,1),
//! `sleep <seconds>`, `mark <text>`. `#` starts a comment.

use std::io::Write;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use engine::alsa::MidiOut;

const USAGE: &str = "usage: surfacesend <script> [--public hw:1,0,0] [--private hw:1,0,1] [--log marks.log]";

#[derive(Debug, PartialEq)]
enum Line {
    Send { private: bool, bytes: Vec<u8> },
    Sleep(Duration),
    Mark(String),
}

fn parse(text: &str) -> Result<Vec<Line>, String> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap().trim();
        if line.is_empty() {
            continue;
        }
        let bad = |why: &str| format!("line {}: {why}: '{line}'", i + 1);
        let (word, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        out.push(match word {
            "pub" | "priv" => {
                let bytes = rest
                    .split_whitespace()
                    .map(|h| u8::from_str_radix(h, 16).map_err(|_| bad("bad hex byte")))
                    .collect::<Result<Vec<u8>, _>>()?;
                if bytes.is_empty() {
                    return Err(bad("no bytes"));
                }
                Line::Send { private: word == "priv", bytes }
            }
            "sleep" => {
                let s: f64 = rest.parse().map_err(|_| bad("bad seconds"))?;
                if !(s >= 0.0 && s.is_finite()) {
                    return Err(bad("bad seconds"));
                }
                Line::Sleep(Duration::from_secs_f64(s))
            }
            "mark" => Line::Mark(rest.to_string()),
            _ => return Err(bad("unknown command")),
        });
    }
    Ok(out)
}

fn main() -> ExitCode {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let (mut script, mut public, mut private, mut log) = (None, "hw:1,0,0".to_string(), "hw:1,0,1".to_string(), None);
    let mut it = argv.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--public" => public = it.next().cloned().unwrap_or_default(),
            "--private" => private = it.next().cloned().unwrap_or_default(),
            "--log" => log = it.next().cloned(),
            s if s.starts_with("--") => {
                eprintln!("surfacesend: unknown flag {s}\n{USAGE}");
                return ExitCode::from(3);
            }
            _ => script = Some(a.clone()),
        }
    }
    let Some(script) = script else {
        eprintln!("{USAGE}");
        return ExitCode::from(3);
    };
    match run(&script, &public, &private, log.as_deref()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("surfacesend: {e}");
            ExitCode::from(1)
        }
    }
}

fn run(script: &str, public: &str, private: &str, log: Option<&str>) -> Result<(), String> {
    let text = std::fs::read_to_string(script).map_err(|e| format!("cannot read '{script}': {e}"))?;
    let lines = parse(&text)?;
    let mut log: Box<dyn Write> = match log {
        Some(p) => Box::new(std::fs::File::create(p).map_err(|e| format!("cannot create '{p}': {e}"))?),
        None => Box::new(std::io::stdout()),
    };
    let mut pubp = MidiOut::open(public)?;
    let mut privp = MidiOut::open(private)?;
    let surface = common::device::Profile::here().surface;
    let every = engine::surface::heartbeat_every(surface);
    for w in surface.startup {
        pubp.send(w).map_err(|e| format!("{public}: {e}"))?;
        std::thread::sleep(Duration::from_millis(3));
    }
    let t0 = Instant::now();
    let mut next_hb = t0 + every;
    let mut heartbeat = |pubp: &mut MidiOut| -> Result<(), String> {
        if Instant::now() >= next_hb {
            pubp.send(surface.heartbeat).map_err(|e| format!("{public}: heartbeat: {e}"))?;
            next_hb += every;
        }
        Ok(())
    };
    for line in &lines {
        match line {
            Line::Send { private: true, bytes } => privp.send(bytes).map_err(|e| format!("{private}: {e}"))?,
            Line::Send { private: false, bytes } => pubp.send(bytes).map_err(|e| format!("{public}: {e}"))?,
            Line::Mark(m) => {
                let _ = writeln!(log, "{:.2} {m}", t0.elapsed().as_secs_f64());
                let _ = log.flush();
            }
            Line::Sleep(d) => {
                let end = Instant::now() + *d;
                while Instant::now() < end {
                    heartbeat(&mut pubp)?;
                    let rem = end.saturating_duration_since(Instant::now());
                    if rem.is_zero() {
                        break;
                    }
                    std::thread::sleep(rem.min(Duration::from_millis(50)));
                }
            }
        }
        heartbeat(&mut pubp)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sends_sleeps_and_marks() {
        let s = "# lights\npub F0 47 7F 01 65 00 04 00 7F 00 00 F7\npriv B0 79 03 # SOUNDS\nsleep 1.5\nmark button SOUNDS (CC 121)\n";
        assert_eq!(
            parse(s).unwrap(),
            vec![
                Line::Send { private: false, bytes: vec![0xF0, 0x47, 0x7F, 0x01, 0x65, 0x00, 0x04, 0x00, 0x7F, 0x00, 0x00, 0xF7] },
                Line::Send { private: true, bytes: vec![0xB0, 0x79, 0x03] },
                Line::Sleep(Duration::from_millis(1500)),
                Line::Mark("button SOUNDS (CC 121)".into()),
            ]
        );
    }

    #[test]
    fn a_bad_line_is_refused_with_its_number() {
        let e = parse("sleep 1\npriv B0 ZZ\n").unwrap_err();
        assert!(e.starts_with("line 2"), "{e}");
        assert!(parse("blink 3\n").unwrap_err().contains("unknown command"));
        assert!(parse("pub\n").unwrap_err().contains("no bytes"));
    }
}
