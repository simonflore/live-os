# Vendored crates

Status: 2026-12-16.

- `i-slint-backend-linuxkms` 1.19.1, from crates.io, used through `[patch.crates-io]` in the workspace
  `Cargo.toml`. Two changes. First, in `fullscreenwindowadapter.rs`: `set_mouse_cursor` always answers
  `MouseCursorHandling::Platform`, so the backend never draws a cursor.
  Seen 2026-12-07: upstream draws its arrow for every cursor but `none`, and Slint resets the cursor to the
  default for any event no TouchArea claims, so a drag in the setlist (a Flickable) showed the arrow even with
  `mouse-cursor: none` everywhere. When Slint is upgraded, copy the new version and make the same change.
- Second change, in `renderer/sw.rs` with `renderer/sw/shadow.rs` (tested in `crates/ui/tests/shadow.rs`):
  when the display's buffers are write-combined (`is_write_combined_memory`, true for DRM dumb buffers),
  the software renderer draws into a buffer in ordinary memory and copies each frame whole into the
  screen's buffer. Seen 2026-12-16: the dumb-buffer display goes round three buffers, so the one handed
  out is three frames old (age 3), which the renderer answers with a full repaint, and it painted straight
  into write-combined memory, where every blend reads back slowly. With the Mixer up, a load figure
  changing a few times a second kept ~75% of a core busy. When Slint is upgraded, check whether upstream
  does this now; if not, make the same change.
