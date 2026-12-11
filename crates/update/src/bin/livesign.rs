// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `livesign`: the release side of over-the-air updates (docs/updates.md).
//!
//!   livesign keygen KEYFILE              a new signing key in KEYFILE (mode 0600, refuses to
//!                                        overwrite); prints the public key for crates/update/src/key.rs
//!   livesign pubkey KEYFILE              the public key of KEYFILE
//!   livesign feed PACKAGE VERSION URL [NOTES_FILE] > update.json
//!                                        the feed for a package (its sha256 and size)
//!   livesign sign FILE                   signs FILE with the key in $LIVEOS_UPDATE_KEY (hex) and
//!                                        writes FILE.sig
//!   livesign verify FILE PUBKEY          checks FILE.sig against PUBKEY (hex)
//!   livesign check FILE                  checks FILE.sig against the key built into Live OS
//!                                        (crates/update/src/key.rs): what the units will do
//!
//! The key is never printed, and `sign` reads it only from the environment (the CI secret).

use std::io::Read;
use std::process::ExitCode;

use sha2::{Digest, Sha256};
use update::{feed, sig};

const USAGE: &str = "usage: livesign keygen KEYFILE | pubkey KEYFILE | feed PACKAGE VERSION URL [NOTES_FILE] | sign FILE | verify FILE PUBKEY | check FILE";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a: Vec<&str> = args.iter().map(String::as_str).collect();
    let r = match a.as_slice() {
        ["keygen", file] => keygen(file),
        ["pubkey", file] => std::fs::read_to_string(file).map_err(|e| format!("{file}: {e}")).and_then(|t| read_seed(&t)).map(|s| println!("{}", sig::public_key(&s))),
        ["feed", pkg, version, url] => make_feed(pkg, version, url, None),
        ["feed", pkg, version, url, notes] => make_feed(pkg, version, url, Some(notes)),
        ["sign", file] => sign(file),
        ["verify", file, key] => verify(file, key),
        ["check", file] => match update::key::public_key() {
            Some(k) => verify(file, &sig::hex(&k)),
            None => Err("this build has no release key (crates/update/src/key.rs): units could not install the feed".into()),
        },
        _ => Err(USAGE.to_string()),
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("livesign: {e}");
            ExitCode::from(1)
        }
    }
}

fn read_seed(text: &str) -> Result<[u8; 32], String> {
    sig::unhex::<32>(text).ok_or_else(|| "not a signing key (64 hex digits)".to_string())
}

fn keygen(file: &str) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let seed = sig::new_seed().map_err(|e| e.to_string())?;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(file).map_err(|e| format!("{file}: {e}"))?;
    writeln!(f, "{}", sig::hex(&seed)).map_err(|e| e.to_string())?;
    eprintln!("livesign: signing key written to {file}; keep it secret, put it in the CI secret LIVEOS_UPDATE_KEY");
    println!("{}", sig::public_key(&seed));
    Ok(())
}

fn make_feed(pkg: &str, version: &str, url: &str, notes: Option<&str>) -> Result<(), String> {
    let mut f = std::fs::File::open(pkg).map_err(|e| format!("{pkg}: {e}"))?;
    let (mut h, mut size, mut buf) = (Sha256::new(), 0u64, vec![0u8; 1 << 16]);
    loop {
        let n = f.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        size += n as u64;
        h.update(&buf[..n]);
    }
    let notes = match notes {
        Some(p) => std::fs::read_to_string(p).map_err(|e| format!("{p}: {e}"))?.trim().to_string(),
        None => String::new(),
    };
    let file = std::path::Path::new(pkg).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let m = feed::Manifest { format: feed::FORMAT, version: version.trim_start_matches('v').to_string(), file, url: url.to_string(), sha256: sig::hex(&h.finalize()), size, notes }.check()?;
    println!("{}", serde_json::to_string_pretty(&m).map_err(|e| e.to_string())?);
    Ok(())
}

fn sign(file: &str) -> Result<(), String> {
    let seed = read_seed(&std::env::var("LIVEOS_UPDATE_KEY").map_err(|_| "no LIVEOS_UPDATE_KEY in the environment".to_string())?)?;
    let body = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    std::fs::write(format!("{file}.sig"), sig::sign(&seed, &body) + "\n").map_err(|e| e.to_string())?;
    eprintln!("livesign: signed {file} for key {}", sig::public_key(&seed));
    Ok(())
}

fn verify(file: &str, key: &str) -> Result<(), String> {
    let key = sig::unhex::<32>(key).ok_or("not a public key (64 hex digits)")?;
    let body = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let s = std::fs::read(format!("{file}.sig")).map_err(|e| format!("{file}.sig: {e}"))?;
    let m = feed::verified(&body, &s, &key)?;
    eprintln!("livesign: {file} is signed, version {}", m.version);
    Ok(())
}
