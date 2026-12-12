// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The feed's signature: ed25519 over a fixed prefix and the feed's bytes, written as one line of
//! hex. The signing key is a 32-byte seed, also one line of hex, kept as a CI secret
//! (`LIVEOS_UPDATE_KEY`) and never in a repository; `livesign` makes one and signs with it.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};

/// Signed before the feed's bytes, so a signature made for anything else never passes as a feed's.
pub const CONTEXT: &[u8] = b"live-os update feed v1\n";

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Exactly `N` bytes of hex, surrounding white space ignored.
pub fn unhex<const N: usize>(text: &str) -> Option<[u8; N]> {
    let t = text.trim();
    if t.len() != 2 * N || !t.is_ascii() {
        return None;
    }
    let mut out = [0u8; N];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u8::from_str_radix(&t[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(out)
}

fn message(body: &[u8]) -> Vec<u8> {
    [CONTEXT, body].concat()
}

/// The signature line for `body`.
pub fn sign(seed: &[u8; 32], body: &[u8]) -> String {
    hex(&SigningKey::from_bytes(seed).sign(&message(body)).to_bytes())
}

/// The public key, as hex, of a seed.
pub fn public_key(seed: &[u8; 32]) -> String {
    hex(SigningKey::from_bytes(seed).verifying_key().as_bytes())
}

/// `signature` (a line of hex) is `public_key`'s for `body`.
pub fn verify(public_key: &[u8; 32], body: &[u8], signature: &str) -> Result<(), String> {
    let key = VerifyingKey::from_bytes(public_key).map_err(|_| "the built-in update key is not a valid key".to_string())?;
    let sig = unhex::<64>(signature).ok_or("the feed's signature is not one")?;
    key.verify_strict(&message(body), &Signature::from_bytes(&sig)).map_err(|_| "the feed's signature does not match: not installing anything from it".to_string())
}

/// A new signing seed, from the OS's random source.
#[cfg(unix)]
pub fn new_seed() -> std::io::Result<[u8; 32]> {
    use std::io::Read;
    let mut seed = [0u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut seed)?;
    Ok(seed)
}

/// A new signing seed, from the OS's random source.
#[cfg(windows)]
pub fn new_seed() -> std::io::Result<[u8; 32]> {
    #[link(name = "bcrypt")]
    extern "system" {
        fn BCryptGenRandom(h_algorithm: *mut core::ffi::c_void, pb_buffer: *mut u8, cb_buffer: u32, dw_flags: u32) -> i32;
    }
    const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    let mut seed = [0u8; 32];
    let status = unsafe { BCryptGenRandom(core::ptr::null_mut(), seed.as_mut_ptr(), seed.len() as u32, BCRYPT_USE_SYSTEM_PREFERRED_RNG) };
    if status < 0 {
        return Err(std::io::Error::other(format!("BCryptGenRandom failed: 0x{:08x}", status as u32)));
    }
    Ok(seed)
}

/// A new signing seed, from the OS's random source.
#[cfg(not(any(unix, windows)))]
pub fn new_seed() -> std::io::Result<[u8; 32]> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "no OS random source available"))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SEED: [u8; 32] = [7; 32];

    #[test]
    fn a_signature_verifies_and_any_change_breaks_it() {
        let pk = unhex::<32>(&public_key(&SEED)).unwrap();
        let s = sign(&SEED, b"{\"version\":\"0.2.0\"}");
        assert_eq!(verify(&pk, b"{\"version\":\"0.2.0\"}", &s), Ok(()));
        assert_eq!(verify(&pk, b"{\"version\":\"0.2.0\"}", &format!("  {s}\n")), Ok(()));
        assert!(verify(&pk, b"{\"version\":\"9.2.0\"}", &s).is_err());
        let other = unhex::<32>(&public_key(&[8; 32])).unwrap();
        assert!(verify(&other, b"{\"version\":\"0.2.0\"}", &s).is_err());
        assert!(verify(&pk, b"x", "").is_err());
        assert!(verify(&pk, b"x", &"zz".repeat(64)).is_err());
    }

    #[test]
    fn a_plain_ed25519_signature_of_the_body_alone_is_not_a_feed_signature() {
        let pk = unhex::<32>(&public_key(&SEED)).unwrap();
        let plain = hex(&SigningKey::from_bytes(&SEED).sign(b"body").to_bytes());
        assert!(verify(&pk, b"body", &plain).is_err());
    }

    #[test]
    fn weak_small_order_key_is_rejected_by_strict_verify() {
        // The identity point [1, 0, ..., 0] is a small-order key that strict verification rejects.
        let mut small_order = [0u8; 32];
        small_order[0] = 1;
        let mut forged_sig = [0u8; 64];
        forged_sig[0] = 1;
        assert!(verify(&small_order, b"body", &hex(&forged_sig)).is_err());
    }

    #[test]
    fn hex_round_trips() {
        assert_eq!(unhex::<3>(&hex(&[0, 0xab, 0xff])), Some([0, 0xab, 0xff]));
        assert_eq!(unhex::<3>("00abf"), None);
        assert_eq!(unhex::<2>("é1"), None);
        assert_eq!(new_seed().unwrap().len(), 32);
    }
}
