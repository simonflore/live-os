// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The public half of the release signing key, built into every unit. Only a feed signed with the
//! matching private key (the CI secret `LIVEOS_UPDATE_KEY`, made with `livesign keygen`) is ever
//! installed. A build without a key here cannot update itself: Settings says so.
//!
//! The private key never changes without a release that carries the new public key first: a unit
//! only trusts the key it was built with.
//!
//! `LIVEOS_UPDATE_PUBKEY` at build time overrides it (a fork with its own releases, or a test feed).

/// 64 hex digits, or `None` until the release key exists. Made 11 Dec 2026 (0.1.1 is the first release
/// that carries it).
pub const RELEASE_KEY: Option<&str> = Some("fb25e621212214ea56639a1b2077f9f14b9698faf87b8111980e0967d82648b9");

/// The key this build trusts.
pub fn public_key() -> Option<[u8; 32]> {
    option_env!("LIVEOS_UPDATE_PUBKEY").filter(|k| !k.is_empty()).or(RELEASE_KEY).and_then(crate::sig::unhex::<32>)
}
