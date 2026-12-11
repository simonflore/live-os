// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The keyboard part of the set, and how the live engine and the UI talk.
//!
//! - `sounds`: a song's sounds per setlist step (layers: plugin, its state, zone, level),
//!   stored as one plain JSON file per setlist song on `/storage`.
//! - `proto`: the engine's socket. The UI sends commands, the engine answers with its whole
//!   view after every change, as JSON lines.

pub mod s4;
pub mod panel;
pub mod s4demo;
pub mod proto;
pub mod sounds;
pub mod arp;
pub mod arp_lib;
pub mod smf;
pub mod parts;
pub mod devices;
pub mod params;
pub mod kind;
pub mod pedals;
pub mod skin;
pub mod catalog;
pub mod fxunits;
pub mod control;
pub mod library;
pub mod samples;
pub mod midi;
pub mod harmony;
