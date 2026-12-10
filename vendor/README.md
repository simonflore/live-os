# Vendored crates

Status: 2026-12-07.

- `i-slint-backend-linuxkms` 1.19.1, from crates.io, used through `[patch.crates-io]` in the workspace
  `Cargo.toml`. One change, in `fullscreenwindowadapter.rs`: `set_mouse_cursor` always answers
  `MouseCursorHandling::Platform`, so the backend never draws a cursor.
  Seen 2026-12-07: upstream draws its arrow for every cursor but `none`, and Slint resets the cursor to the
  default for any event no TouchArea claims, so a drag in the setlist (a Flickable) showed the arrow even with
  `mouse-cursor: none` everywhere. When Slint is upgraded, copy the new version and make the same change.
