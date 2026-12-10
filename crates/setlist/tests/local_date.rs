// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! `today_local` follows the TZ variable. Seen 2026-12-07: the MPC's own zone is UTC
//! (/etc/localtime -> Universal) but it has Europe/Brussels, so the service sets TZ.
//! Its own test binary: it sets TZ for the whole process.

use std::time::{SystemTime, UNIX_EPOCH};

#[test]
fn today_local_follows_tz() {
    std::env::set_var("TZ", "Etc/GMT-14"); // UTC+14: the date differs from UTC for 14 h a day
    let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    let want = setlist::date_of(now + 14 * 3600);
    let got = setlist::today_local();
    // Allow the minute boundary: compare against both sides of the call.
    let now2 = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
    assert!(got == want || got == setlist::date_of(now2 + 14 * 3600), "got {got}, want {want}");
}
