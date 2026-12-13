// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Code the binaries share: the fixed chord pattern, the per-call timing report and the
//! real-time setup of an audio thread.
pub mod device;
pub mod drives;
pub mod panic;
pub mod pattern;
pub mod plugin_env;
pub mod reports;
pub mod rt;
pub mod stats;
