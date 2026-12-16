// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The vendored linuxkms backend's shadow buffer (vendor/i-slint-backend-linuxkms/renderer/sw/shadow.rs):
//! the backend only builds on Linux, so its one plain-Rust file is tested here, on the Mac.
//!
//! Seen 2026-12-16: with the Mixer up, mpc-ui kept ~75% of a core busy while the set was silent. The
//! unit draws into DRM dumb buffers, three in turn, so the one drawn into is always three frames old:
//! Slint's software renderer then repaints the whole screen, and does it in write-combined memory,
//! where every blend reads back slowly. A load figure changing on the Mixer cost a full frame.

#[path = "../../../vendor/i-slint-backend-linuxkms/renderer/sw/shadow.rs"]
mod shadow;
use shadow::Shadow;

#[test]
fn the_first_frame_is_drawn_whole_and_every_later_one_only_where_it_changed() {
    let mut s = Shadow::default();
    let mut ages = Vec::new();
    for _ in 0..4 {
        let mut target = vec![0u8; 16];
        s.frame(&mut target, |_, age| {
            ages.push(age);
            Ok::<(), ()>(())
        })
        .unwrap();
    }
    // 0: draw everything; 1: the buffer holds the last frame, draw what changed.
    assert_eq!(ages, [0, 1, 1, 1]);
}

#[test]
fn each_screen_buffer_gets_the_whole_frame_however_old_it_was() {
    let mut s = Shadow::default();
    // Three screen buffers in turn, as the dumb buffers go round.
    let mut screens = [vec![0u8; 8], vec![0u8; 8], vec![0u8; 8]];
    // Frame 1 paints everything 1; then each frame changes one pixel (byte), as a partial repaint does.
    for (n, screen) in [0usize, 1, 2, 0, 1].into_iter().enumerate() {
        s.frame(&mut screens[screen], |px, age| {
            if age == 0 {
                px.fill(1);
            } else {
                px[n] = 9;
            }
            Ok::<(), ()>(())
        })
        .unwrap();
        // Frame 1 painted 1s; frames 2.. each set one more byte to 9.
        let mut want = vec![1u8; 8];
        want[1..=n].fill(9);
        assert_eq!(screens[screen], want, "frame {n} on screen buffer {screen}");
    }
}

#[test]
fn a_new_size_or_a_failed_frame_starts_again_from_a_whole_frame() {
    let mut s = Shadow::default();
    let mut ages = Vec::new();
    let mut ok = |px: &mut [u8], age: u8| {
        ages.push((px.len(), age));
        Ok::<(), ()>(())
    };
    s.frame(&mut [0u8; 8], &mut ok).unwrap();
    s.frame(&mut [0u8; 12], &mut ok).unwrap();
    s.frame(&mut [0u8; 12], &mut ok).unwrap();
    assert!(s.frame(&mut [0u8; 12], |_, _| Err("lost")).is_err());
    s.frame(&mut [0u8; 12], &mut ok).unwrap();
    assert_eq!(ages, [(8, 0), (12, 0), (12, 1), (12, 0)]);
}

#[test]
fn the_pixels_start_on_a_whole_pixel_boundary() {
    // The renderer reads them as 32-bit pixels: a misaligned start would panic in bytemuck.
    let mut s = Shadow::default();
    for len in [8usize, 4096, 4 * 800 * 1280] {
        s.frame(&mut vec![0u8; len], |px, _| {
            assert_eq!(px.len(), len);
            assert_eq!(px.as_ptr() as usize % 8, 0);
            Ok::<(), ()>(())
        })
        .unwrap();
    }
}
