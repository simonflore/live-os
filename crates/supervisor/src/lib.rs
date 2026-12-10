// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The supervisor: runs the engine, restarts it, drops into safe mode on a crash loop, and hands
//! the unit back to the stock MPC app when asked.

pub mod config;
pub mod policy;
pub mod watchdog;
