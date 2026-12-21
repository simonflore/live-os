// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Packs an SFZ piano into a Live Piano kit (`.lpk`).
//!
//! `lpk-pack <piano.sfz> <out.lpk> [--name NAME] [--credit TEXT] [--category Grand] [--trim-db 60] [--max-seconds 0]`

use std::path::PathBuf;
use std::process::ExitCode;

use live_piano::pack::{convert, PackOptions};
use live_piano::sfz;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    let mut files = Vec::new();
    let mut opts = PackOptions::default();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--name" => opts.name = args.next().unwrap_or_default(),
            "--credit" => opts.credit = args.next().unwrap_or_default(),
            "--category" => opts.category = args.next().unwrap_or_default(),
            "--trim-db" => opts.trim_db = args.next().and_then(|v| v.parse().ok()).unwrap_or(60.0),
            "--max-seconds" => opts.max_seconds = args.next().and_then(|v| v.parse().ok()).unwrap_or(0.0),
            "-h" | "--help" => {
                eprintln!("usage: lpk-pack <piano.sfz> <out.lpk> [--name NAME] [--credit TEXT] [--category Grand] [--trim-db 60] [--max-seconds 0]");
                return ExitCode::SUCCESS;
            }
            _ => files.push(PathBuf::from(a)),
        }
    }
    let [sfz_path, out] = files.as_slice() else {
        eprintln!("usage: lpk-pack <piano.sfz> <out.lpk> [--name NAME] [--credit TEXT] [--category Grand] [--trim-db 60] [--max-seconds 0]");
        return ExitCode::from(2);
    };
    let text = match std::fs::read(sfz_path) {
        Ok(b) => String::from_utf8_lossy(&b).into_owned(),
        Err(e) => {
            eprintln!("{}: {e}", sfz_path.display());
            return ExitCode::FAILURE;
        }
    };
    let base = sfz_path.parent().unwrap_or(std::path::Path::new("."));
    let inst = sfz::parse(&text, base);
    if opts.name.is_empty() {
        opts.name = sfz_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    }
    for (op, n) in &inst.ignored {
        eprintln!("not used: {op} ({n}x)");
    }
    match convert(&inst, out, &opts) {
        Ok(r) => {
            let mb = |b: u64| b as f64 / 1e6;
            println!(
                "{}: {} regions, {} samples; source {:.0} MB, 16-bit trimmed {:.0} MB, pack {:.0} MB",
                out.display(),
                r.regions,
                r.samples,
                mb(r.source_bytes),
                mb(r.pcm16_bytes),
                mb(r.pack_bytes)
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
