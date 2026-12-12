// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Foot controllers on the ALSA sequencer: Bluetooth MIDI devices (BlueZ makes each one a
//! sequencer client, never a raw MIDI device) and anything else that only shows up there.
//!
//! libasound is opened at run time (`dlopen`), so lived builds and runs without it; without it,
//! or with no matching device, this simply finds nothing. Clients whose name contains one of the
//! given words (any case) are subscribed to as they appear; it looks again every two seconds, so
//! a pedal switched on mid-set is picked up. Ours. Seen: libasound.so.2 and bluetoothd with its
//! MIDI plugin are on the unit (2026-12-08); not yet tried with a Bluetooth footswitch.

use std::ffi::{c_char, c_int, c_uint, c_void, CStr, CString};
use std::time::{Duration, Instant};

type Seq = c_void;
type Info = c_void;

struct Lib {
    open: unsafe extern "C" fn(*mut *mut Seq, *const c_char, c_int, c_int) -> c_int,
    set_name: unsafe extern "C" fn(*mut Seq, *const c_char) -> c_int,
    port: unsafe extern "C" fn(*mut Seq, *const c_char, c_uint, c_uint) -> c_int,
    connect_from: unsafe extern "C" fn(*mut Seq, c_int, c_int, c_int) -> c_int,
    input: unsafe extern "C" fn(*mut Seq, *mut *mut u8) -> c_int,
    ci_malloc: unsafe extern "C" fn(*mut *mut Info) -> c_int,
    ci_set_client: unsafe extern "C" fn(*mut Info, c_int),
    ci_next: unsafe extern "C" fn(*mut Seq, *mut Info) -> c_int,
    ci_client: unsafe extern "C" fn(*const Info) -> c_int,
    ci_name: unsafe extern "C" fn(*const Info) -> *const c_char,
    pi_malloc: unsafe extern "C" fn(*mut *mut Info) -> c_int,
    pi_set_client: unsafe extern "C" fn(*mut Info, c_int),
    pi_set_port: unsafe extern "C" fn(*mut Info, c_int),
    pi_next: unsafe extern "C" fn(*mut Seq, *mut Info) -> c_int,
    pi_port: unsafe extern "C" fn(*const Info) -> c_int,
    pi_caps: unsafe extern "C" fn(*const Info) -> c_uint,
}

fn load() -> Option<Lib> {
    // SAFETY: dlopen/dlsym with NUL-terminated names; each symbol is cast to the signature
    // libasound documents for it. The library is never closed.
    unsafe {
        let h = libc::dlopen(c"libasound.so.2".as_ptr(), libc::RTLD_NOW);
        if h.is_null() {
            return None;
        }
        macro_rules! sym {
            ($n:literal) => {{
                let p = libc::dlsym(h, concat!($n, "\0").as_ptr() as *const c_char);
                if p.is_null() {
                    return None;
                }
                std::mem::transmute(p)
            }};
        }
        Some(Lib {
            open: sym!("snd_seq_open"),
            set_name: sym!("snd_seq_set_client_name"),
            port: sym!("snd_seq_create_simple_port"),
            connect_from: sym!("snd_seq_connect_from"),
            input: sym!("snd_seq_event_input"),
            ci_malloc: sym!("snd_seq_client_info_malloc"),
            ci_set_client: sym!("snd_seq_client_info_set_client"),
            ci_next: sym!("snd_seq_query_next_client"),
            ci_client: sym!("snd_seq_client_info_get_client"),
            ci_name: sym!("snd_seq_client_info_get_name"),
            pi_malloc: sym!("snd_seq_port_info_malloc"),
            pi_set_client: sym!("snd_seq_port_info_set_client"),
            pi_set_port: sym!("snd_seq_port_info_set_port"),
            pi_next: sym!("snd_seq_query_next_port"),
            pi_port: sym!("snd_seq_port_info_get_port"),
            pi_caps: sym!("snd_seq_port_info_get_capability"),
        })
    }
}

const OPEN_INPUT: c_int = 2;
const NONBLOCK: c_int = 1;
const CAP_READ: c_uint = 1 << 0;
const CAP_WRITE: c_uint = 1 << 1;
const CAP_SUBS_READ: c_uint = 1 << 5;
const CAP_SUBS_WRITE: c_uint = 1 << 6;
const TYPE_MIDI_GENERIC: c_uint = 1 << 1;
const TYPE_APPLICATION: c_uint = 1 << 20;

/// A sequencer event (snd_seq_event_t, 28 bytes) as a MIDI message, for the kinds a pedal sends.
pub fn decode(ev: &[u8; 28]) -> Option<[u8; 3]> {
    let ch = ev[16] & 0x0F;
    let u32_at = |i: usize| u32::from_ne_bytes([ev[i], ev[i + 1], ev[i + 2], ev[i + 3]]);
    match ev[0] {
        6 => Some([0x90 | ch, ev[17] & 0x7F, ev[18] & 0x7F]),
        7 => Some([0x80 | ch, ev[17] & 0x7F, ev[18] & 0x7F]),
        10 => Some([0xB0 | ch, (u32_at(20) & 0x7F) as u8, (u32_at(24) & 0x7F) as u8]),
        11 => Some([0xC0 | ch, (u32_at(24) & 0x7F) as u8, 0]),
        _ => None,
    }
}

pub fn wanted(name: &str, words: &[String]) -> bool {
    let n = name.to_lowercase();
    words.iter().any(|w| n.contains(&w.to_lowercase()))
}

/// Reconciles `joined` against the ports `seen` on this scan: drops ports that disappeared (so a
/// reconnecting Bluetooth MIDI pedal re-subscribes even when BlueZ reuses its client/port id) and
/// connects any newly seen port. Returns the newly joined ports.
fn sync_joined<K: Copy + PartialEq>(joined: &mut Vec<K>, seen: &[K], mut connect: impl FnMut(K) -> bool) -> Vec<K> {
    joined.retain(|k| seen.contains(k));
    let mut added = Vec::new();
    for &k in seen {
        if !joined.contains(&k) && connect(k) {
            joined.push(k);
            added.push(k);
        }
    }
    added
}

/// Runs forever: subscribes to matching clients and hands their messages to `out`.
pub fn run(words: Vec<String>, mut out: impl FnMut([u8; 3])) {
    let Some(lib) = load() else {
        eprintln!("lived: no libasound: no Bluetooth or sequencer pedals this run");
        return;
    };
    let mut seq: *mut Seq = std::ptr::null_mut();
    let name = CString::new("lived").unwrap();
    // SAFETY: calls into libasound with pointers it hands out or owns; see `load`.
    unsafe {
        if (lib.open)(&mut seq, c"default".as_ptr(), OPEN_INPUT, NONBLOCK) < 0 {
            eprintln!("lived: sequencer: can't open, no Bluetooth pedals this run");
            return;
        }
        (lib.set_name)(seq, name.as_ptr());
        let port = (lib.port)(seq, c"Pedals".as_ptr(), CAP_WRITE | CAP_SUBS_WRITE, TYPE_MIDI_GENERIC | TYPE_APPLICATION);
        if port < 0 {
            eprintln!("lived: sequencer: no port, no Bluetooth pedals this run");
            return;
        }
        let (mut ci, mut pi) = (std::ptr::null_mut(), std::ptr::null_mut());
        (lib.ci_malloc)(&mut ci);
        (lib.pi_malloc)(&mut pi);
        let mut joined: Vec<(c_int, c_int)> = Vec::new();
        let debug = std::env::var_os("LIVED_SEQ_DEBUG").is_some();
        let mut scanned: Option<Instant> = None;
        loop {
            if scanned.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
                scanned = Some(Instant::now());
                let mut seen: Vec<(c_int, c_int)> = Vec::new();
                let mut names: Vec<((c_int, c_int), String)> = Vec::new();
                (lib.ci_set_client)(ci, -1);
                while (lib.ci_next)(seq, ci) >= 0 {
                    let client = (lib.ci_client)(ci);
                    let cname = CStr::from_ptr((lib.ci_name)(ci)).to_string_lossy().into_owned();
                    if debug {
                        eprintln!("lived: sequencer client {client} {cname:?}");
                    }
                    if !wanted(&cname, &words) {
                        continue;
                    }
                    (lib.pi_set_client)(pi, client);
                    (lib.pi_set_port)(pi, -1);
                    while (lib.pi_next)(seq, pi) >= 0 {
                        let p = (lib.pi_port)(pi);
                        let caps = (lib.pi_caps)(pi);
                        if debug {
                            eprintln!("lived: sequencer port {client}:{p} caps {caps:#x}");
                        }
                        if caps & (CAP_READ | CAP_SUBS_READ) == CAP_READ | CAP_SUBS_READ {
                            seen.push((client, p));
                            names.push(((client, p), cname.clone()));
                        }
                    }
                }
                for (client, p) in sync_joined(&mut joined, &seen, |(c, p)| (lib.connect_from)(seq, port, c, p) >= 0) {
                    let cname = names.iter().find(|&&(k, _)| k == (client, p)).map_or("", |(_, n)| n.as_str());
                    eprintln!("lived: pedals from {cname} ({client}:{p})");
                }
            }
            let mut ev: *mut u8 = std::ptr::null_mut();
            let r = (lib.input)(seq, &mut ev);
            if r >= 0 && !ev.is_null() {
                let bytes: &[u8; 28] = &*(ev as *const [u8; 28]);
                if let Some(m) = decode(bytes) {
                    out(m);
                }
            } else {
                std::thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_become_midi() {
        let mut ev = [0u8; 28];
        ev[0] = 10;
        ev[16] = 1;
        ev[20..24].copy_from_slice(&20u32.to_ne_bytes());
        ev[24..28].copy_from_slice(&127i32.to_ne_bytes());
        assert_eq!(decode(&ev), Some([0xB1, 20, 127]));
        ev[0] = 11;
        ev[24..28].copy_from_slice(&4i32.to_ne_bytes());
        assert_eq!(decode(&ev), Some([0xC1, 4, 0]));
        ev[0] = 6;
        ev[17] = 60;
        ev[18] = 100;
        assert_eq!(decode(&ev), Some([0x91, 60, 100]));
        ev[0] = 36; // clock: not a pedal
        assert_eq!(decode(&ev), None);
    }

    #[test]
    fn clients_by_name() {
        let w = vec!["FootCtrl".to_string(), "chocolate".to_string()];
        assert!(wanted("FootCtrl Bluetooth", &w));
        assert!(wanted("M-VAVE Chocolate Plus", &w));
        assert!(!wanted("MPC Key 37", &w));
    }

    #[test]
    fn disconnected_pedal_resubscribes_when_reconnected_with_same_id() {
        let mut joined = Vec::new();
        let mut connects = 0u32;
        assert_eq!(sync_joined(&mut joined, &[(128, 0)], |_| { connects += 1; true }), vec![(128, 0)]);
        assert_eq!(connects, 1);
        // Still connected: does not reconnect.
        assert!(sync_joined(&mut joined, &[(128, 0)], |_| { connects += 1; true }).is_empty());
        assert_eq!(connects, 1);
        // Disconnected: pruned from joined.
        assert!(sync_joined(&mut joined, &[], |_| { connects += 1; true }).is_empty());
        assert!(joined.is_empty());
        // Reconnected with the exact same (client, port): re-subscribes.
        assert_eq!(sync_joined(&mut joined, &[(128, 0)], |_| { connects += 1; true }), vec![(128, 0)]);
        assert_eq!(connects, 2);
    }
}
