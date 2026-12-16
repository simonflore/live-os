// Copyright (C) 2026 Gigmeister. Ours (mpc-live-os), not upstream Slint; see vendor/README.md.
// SPDX-License-Identifier: GPL-3.0-only OR LicenseRef-Slint-Royalty-free-2.0 OR LicenseRef-Slint-Software-3.0

//! A frame drawn in ordinary memory, then copied whole into the screen's buffer.
//!
//! DRM dumb buffers are write-combined: reading them back (every blend does) is very slow. And the
//! dumb-buffer display goes round three buffers, so the one handed out is three frames old, which
//! Slint's software renderer can only answer with a full repaint. Drawing here instead, the frame
//! before is always in place (only what changed is drawn), and the screen's buffer gets a plain
//! sequential copy, which write-combined memory takes fast. Plain Rust: tested on the Mac
//! (crates/ui/tests/shadow.rs).

const ALIGN: usize = 8;

/// The last frame, kept in ordinary memory.
#[derive(Default)]
pub struct Shadow {
    pixels: Vec<u8>,
    /// The frame's size in bytes (the pixels have `ALIGN` more, to start aligned).
    len: usize,
    /// The pixels hold the last frame drawn (false at first, after a new size or a failed frame).
    filled: bool,
}

impl Shadow {
    /// Draws a frame and copies it into `target` (the screen's buffer, `pitch * height` bytes).
    /// `draw` gets the shadow's pixels, laid out as `target`'s, and their age in the renderer's terms:
    /// 0, draw everything; 1, they hold the last frame.
    pub fn frame<E>(
        &mut self,
        target: &mut [u8],
        draw: impl FnOnce(&mut [u8], u8) -> Result<(), E>,
    ) -> Result<(), E> {
        let len = target.len();
        if self.len != len {
            // Room to start on an 8-byte boundary: the renderer reads the bytes as whole pixels.
            self.pixels = vec![0; len + ALIGN];
            self.len = len;
            self.filled = false;
        }
        let at = self.pixels.as_ptr().align_offset(ALIGN).min(ALIGN);
        let pixels = &mut self.pixels[at..at + len];
        let age = u8::from(self.filled);
        self.filled = false;
        draw(pixels, age)?;
        self.filled = true;
        target.copy_from_slice(pixels);
        Ok(())
    }
}
