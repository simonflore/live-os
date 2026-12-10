# setlist

Status: 2026-12-10.

The Set: one gig's setlist, read-only and cached on the device so the gig works offline. This crate holds the
model, the `Source` and `Library` traits, the plain-text file source, the extension source (a command that
prints a Set as JSON, see `docs/EXTENSIONS.md`) and the cache.

## What it does

- Models a set: songs with title, key as played, tempo, meter, count-in, end rule, chords, steps keyed by a step
  ID and the step sequence (a step can repeat), an optional program change per step; note rows as breaks, cue
  cards and lines; group and section marker per song.
- Decides medley boundaries: a break or cue card stops; inside a placed group its override, else its kind;
  elsewhere the setlist's medley mode.
- Caches the set atomically (temp file, fsync, rename, fsync of the directory) and keeps the previous copy as
  `.bak`. A failed sync writes nothing and returns the cached copy.

## Not settled

- Today's date is UTC unless the source gives a local date. Near midnight they differ unless the MPC runs on UTC.
- A song and a note at the same position: the song is put first.
