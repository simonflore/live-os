// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Calendar dates as setlist sources write them ("YYYY-MM-DD"), without a date library.

use std::time::{SystemTime, UNIX_EPOCH};

// Howard Hinnant's days_from_civil / civil_from_days.
fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = z.div_euclid(146097);
    let doe = z - era * 146097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

fn parse(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let y: i64 = s[0..4].parse().ok()?;
    let m: u32 = s[5..7].parse().ok()?;
    let d: u32 = s[8..10].parse().ok()?;
    ((1..=12).contains(&m) && (1..=31).contains(&d)).then(|| days_from_civil(y, m, d))
}

fn fmt(days: i64) -> String {
    let (y, m, d) = civil_from_days(days);
    format!("{y:04}-{m:02}-{d:02}")
}

/// The day before a "YYYY-MM-DD" date.
pub fn day_before(date: &str) -> Option<String> {
    parse(date).map(|d| fmt(d - 1))
}

fn now_secs() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

/// The UTC date of a Unix time.
pub fn date_of(secs: i64) -> String {
    fmt(secs.div_euclid(86400))
}

/// Today in the local time zone (the TZ variable, else /etc/localtime), as rigd does. Seen
/// 2026-12-07: the MPC's /etc/localtime is UTC, so the service sets TZ=Europe/Brussels.
pub fn today_local() -> String {
    let now = now_secs();
    let t = now as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // localtime_r reads TZ; tzset makes a TZ set after start-up count.
    let off = unsafe {
        tzset();
        if libc::localtime_r(&t, &mut tm).is_null() { 0 } else { tm.tm_gmtoff as i64 }
    };
    date_of(now + off)
}

extern "C" {
    fn tzset();
}

/// Today in UTC.
pub fn today_utc() -> String {
    fmt(now_secs().div_euclid(86400))
}

/// Now in UTC, "YYYY-MM-DDTHH:MM:SSZ".
pub fn now_utc() -> String {
    let s = now_secs();
    let t = s.rem_euclid(86400);
    format!("{}T{:02}:{:02}:{:02}Z", fmt(s.div_euclid(86400)), t / 3600, t / 60 % 60, t % 60)
}
