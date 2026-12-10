// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The DIN out carries about 3000 bytes a second: a pitch-bend sweep, channel aftertouch
//! and the mod wheel together can send more than that. Ours (review, 2026-12-08): what queued up
//! since the last write is thinned to the latest value of each continuous controller, so the
//! instrument on DIN never lags behind the keys, and notes, switches and program changes all go out in order.

/// Messages as the DIN ring holds them: the bytes and how many of them count.
pub type Msg = ([u8; 3], u8);

/// What a later message of the same kind replaces: pitch bend and channel aftertouch per
/// channel, poly aftertouch per note, continuous controllers (1-31 and 33-63) per number. Bank
/// selects (0, 32), switches (64 and up), notes and programs replace nothing.
fn key(m: &Msg) -> Option<(u8, u8)> {
    let (status, d1) = (m.0[0], m.0[1]);
    match status & 0xF0 {
        0xE0 | 0xD0 => Some((status, 0)),
        0xA0 => Some((status, d1)),
        0xB0 if (1..64).contains(&d1) && d1 != 32 => Some((status, d1)),
        _ => None,
    }
}

/// Keeps, of each continuous controller in `batch`, only its last value, where that one was.
pub fn coalesce(batch: &mut Vec<Msg>) {
    let mut i = 0;
    while i < batch.len() {
        let later = key(&batch[i]).is_some_and(|k| batch[i + 1..].iter().any(|m| key(m) == Some(k)));
        if later {
            batch.remove(i);
        } else {
            i += 1;
        }
    }
}

/// The bytes of `batch`, in order, for one write.
pub fn bytes(batch: &[Msg], out: &mut Vec<u8>) {
    out.clear();
    for (m, n) in batch {
        out.extend_from_slice(&m[..*n as usize]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_sweep_is_thinned_to_its_latest_value_and_notes_stay_in_order() {
        let mut b: Vec<Msg> = vec![
            ([0xE0, 0, 60], 3),
            ([0x90, 60, 100], 3),
            ([0xE0, 0, 70], 3),
            ([0xD0, 10, 0], 2),
            ([0xB0, 1, 5], 3),
            ([0xB0, 64, 127], 3),
            ([0xD0, 20, 0], 2),
            ([0xB0, 1, 9], 3),
            ([0x80, 60, 0], 3),
            ([0xE0, 0, 64], 3),
            ([0xB0, 0, 1], 3),
            ([0xB0, 0, 2], 3),
        ];
        coalesce(&mut b);
        assert_eq!(
            b,
            vec![([0x90, 60, 100], 3), ([0xB0, 64, 127], 3), ([0xD0, 20, 0], 2), ([0xB0, 1, 9], 3), ([0x80, 60, 0], 3), ([0xE0, 0, 64], 3), ([0xB0, 0, 1], 3), ([0xB0, 0, 2], 3)]
        );
        let mut out = Vec::new();
        bytes(&b[2..3], &mut out);
        assert_eq!(out, [0xD0, 20]);
    }
}
