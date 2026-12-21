# Live Piano

Status: 2026-12-17 (controls and panel added). Prototype, built and tested in the cloud (x86 and an aarch64 cross-build). Not yet
run on the MPC.

A sampled stage piano that ships with Live OS. Ours from scratch, GPL-3.0-or-later like the rest. It
plays openly licensed piano sets, packed small and read from disk as they play, so a big grand costs
little memory.

## How it fits together

- `lpk-pack` turns an SFZ piano (the open sample format) into one `.lpk` kit file. Each sample is cut
  where it stays 60 dB under its peak, rounded to 16-bit, and stored with a lossless codec of our own
  (`src/codec.rs`: fixed predictors, channel pairing, Rice codes, 2048-frame blocks).
- The plugin maps the kit file into memory. Only the pages a voice plays are read; they are shared
  between every Live Piano using the same kit and the kernel can drop them again. The first 4 blocks
  (170 ms) of every sample are read and pinned at load, and a helper thread reads 8 blocks ahead of
  every playing voice. A voice decodes one block (43 ms) at a time on the audio thread, without
  allocating.
- Kits: `*.lpk` in the plugin folder's `Content/` (or `LIVE_PIANO_CONTENT`), then the sound library's `sounds/piano/` (Get sounds in Live OS). The Kit control picks
  one; the state keeps it by name.

## Controls

Ours (2026-12-17): the controls a stage piano player expects, written from the general idea of each
(no other instrument's code or data). `src/params.rs` holds them.

| Control | What it does |
| --- | --- |
| Volume | Output level, -40 to +6 dB; -6 dB at the default, to leave room for chords |
| Timbre | Soft (high shelf -8 dB at 2.5 kHz), Natural (the kit as recorded), Mid (+5 dB bell at 1 kHz), Bright (high shelf +7 dB at 3 kHz) |
| Touch | Light, Medium, Heavy: the strike's velocity raised to 0.55, 1 or 1.9 before it picks a layer |
| Dyn Comp | Off, 1, 2, 3: an output compressor above -24 dBFS (2:1, 4:1, 8:1) with 2.5 dB make-up per step |
| Release | How fast the dampers stop a note: a quarter to 4x the kit's own release |
| Soft Release | The dampers fall 2.5x slower |
| Sustain | Key up leaves the note ringing, as if the pedal stayed down |
| String Res | While the dampers are up, a struck key sets the strings an octave and an octave and a fifth above ringing along (its partners' samples at -26/-30 dB, rising in over 120 ms); pedal up damps them |
| Pedal Noise | Plays the kit's pedal up and down sounds |
| Octave | -2 to +2; a held key comes up where it went down |
| Kit | Which kit plays (picked from the panel's list) |

The pedals: sustain (CC 64), sostenuto (CC 66: holds the keys down when it went down) and soft
(CC 67: keys strike 15 velocity steps softer).

## The panel

`liveos-panel.json` in the plugin folder gives Live Piano its own page on the Sound page (PANEL), in
Live OS's own design (`"look": "os"`, `crates/ui/ui/ospanel.slint`): a map TOUCH > PIANO > TIMBRE >
DYN COMP > OUT with PEDAL under PIANO, the open section's display beside its keys, the four Q-Links
along the bottom. PIANO lists the kits by category (`category` in the kit, `lpk-pack --category`).
The plugin answers the panel's questions (`hello`, `params`, `catalog`, `pick`; docs/EXTENSIONS.md).
Screens: `SHOTS_PIANO=1 cargo run -p ui --example shots -- OUTDIR`.

## What it plays from an SFZ file

Keys and velocity layers, pitch from the key centre (cubic interpolation), velocity tracking, release
time, key-up regions (`trigger=release`) with `rt_decay`, controller-triggered regions (pedal noise,
`on_locc64`/`on_hicc64`), random alternation (`lorand`/`hirand`) and exclusive groups
(`group`/`off_by`). The sustain pedal holds keys; pedal up damps them and plays their key-up sounds.
Striking a ringing key damps the old sound in 0.3 s. 96 voices; the quietest fading one gives way.
`lpk-pack` lists every opcode it ignored.

## Seen (cloud machine, 2026-12-17)

- Salamander Grand Piano V3 (CC-BY 3.0, 48 kHz 24-bit, 641 samples): 1,961 MB of WAV files became a
  196 MB kit (FLAC level 8 of the same audio: 185 MB). Packing took 100 s.
- Opening the kit: 4 ms with the file cached, 0.9 MB of the process's own memory.
- Playing, own memory 6-8 MB. 64 voices held by the pedal: 4.6% of one core (Xeon 2.3 GHz),
  15 ns per voice-sample. The MPC's A76 cores are expected 3-5x slower on this (not measured).
- A 14 s demo (scale, pedalled chords, fast run) rendered with no clicks: largest sample-to-sample step
  0.058. Project files: `open-piano/live-piano-salamander-demo.mp3`; with String Res on (the default):
  `live-piano-salamander-demo-2.mp3`.
- With String Res on, 32 keys held by the pedal play 74 voices: 4.8% of one core, 14 ns per
  voice-sample.

## Not done yet

- Not run on the MPC: CPU on A76, disk reads under 64 voices, and how it behaves when vsthost locks
  all memory (`mlockall` without on-fault would read the whole kit at load; the plugin unlocks it again).
- Decay loops (cutting long tails at 8-12 s would bring Salamander to 110-144 MB).
- The kit download in Get plugins; Unison; tone sets made for electric pianos.
- String resonance is sample-based (partner keys); a resonator bank excited by the output, and
  strings of keys held down silently ringing along, are ideas still open.
- A Live OS build step: `tools/spike/build-aarch64.sh` builds it; the release scripts don't ship it yet
  (no kit in the package).

## Building and testing

- `cargo test -p live-piano` (codec, SFZ, engine, and the plugin loaded by our host).
- `cargo run --release -p live-piano --bin lpk-pack -- piano.sfz Kit.lpk --name "Kit" --credit "..."`
- `cargo run --release -p live-piano --example play -- Kit.lpk demo.wav` or `-- Kit.lpk --bench 64`.
