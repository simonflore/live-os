// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Fetches kits from a catalog and packs them, as the plugin does when one is picked on the MPC.
//!
//! `kit-get <catalog.json> <out folder> [kit name ...]` (no names: every kit). Downloads go
//! through `curl` (which honours the machine's proxy settings), not the plugin's own client.

use std::io;
use std::process::Command;

use live_sampler::catalog::{install, Catalog};

fn curl(url: &str) -> io::Result<Vec<u8>> {
    let out = Command::new("curl").args(["-sSfL", "--retry", "3", "--max-time", "600", url]).output()?;
    if !out.status.success() {
        return Err(io::Error::other(format!("{url}: {}", String::from_utf8_lossy(&out.stderr).trim())));
    }
    Ok(out.stdout)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: kit-get <catalog.json> <out folder> [kit name ...]");
        std::process::exit(2);
    }
    let text = std::fs::read_to_string(&args[0]).unwrap_or_else(|e| panic!("{}: {e}", args[0]));
    let cat = Catalog::parse(&text).unwrap_or_else(|e| panic!("{}: {e}", args[0]));
    let dir = std::path::Path::new(&args[1]);
    std::fs::create_dir_all(dir).expect("out folder");
    let wanted = &args[2..];
    let mut failed = 0;
    for kit in cat.kits.iter().filter(|k| wanted.is_empty() || wanted.contains(&k.name)) {
        let t = std::time::Instant::now();
        match install(kit, dir, &mut curl, &mut |_| {}) {
            Ok(p) => println!("{}: {} ({:.1} MB, {:.0} s)", kit.name, p.display(), std::fs::metadata(&p).map(|m| m.len() as f64 / 1e6).unwrap_or(0.0), t.elapsed().as_secs_f32()),
            Err(e) => {
                eprintln!("{}: {e}", kit.name);
                failed += 1;
            }
        }
    }
    std::process::exit(if failed > 0 { 1 } else { 0 });
}
