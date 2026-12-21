# Live Sampler

Status: 2026-12-20, prototype. The sample synth that ships with Live OS: plays kits of recorded notes
(mallets, organs, winds, plucked strings, bowed pads) with the controls a stage sampler needs, and gets new
kits from a catalog of open sample sets straight from its panel. GPL-3.0-or-later, written from scratch.

## Shape

- **Kits** are `.lpk` files (`plugins/live-kit`, the same format and streaming as Live Piano): lossless,
  read from disk as notes play, the first blocks of each sample kept in memory.
- **Loops**: an SFZ's `loop_mode` (`no_loop`, `one_shot`, `loop_continuous`, `loop_sustain`) and
  `loop_start`/`loop_end`, or the WAV file's own loop. Held sounds without a loop get one when they are packed
  (a crossfade taken from 30-80% of the sample), so organs, winds and pads hold as long as the key.
- **Keys**: Octave, Transpose, Fine, Bend Range; Voice Mode Poly (32 voices), Mono, Legato; Glide; Vibrato
  Off/On/Wheel/AfterTouch with its rate and depth; Start (play from up to 0.13 s into the sample).
- **Filter**: Off, LP12, LP24, HP, BP, Cutoff, Resonance, Key Track; its own ADSR with amount and velocity.
- **Amp**: ADSR, velocity Off/Light/Full (on top of the kit's own velocity layers).
- **LFO**: Triangle, Saw, Square, S/H to Pitch, Filter, Amp or Pan; free or synced to the song's tempo;
  LFO Key restarts it at the first key.
- **Tape**: wow and flutter, tape saturation and top-end loss, hiss while notes play, and Tape Limit 8 s
  (a note fades out after 8 seconds, as a tape-replay keyboard's tapes run out). Ours: the tape character
  is the sampler's own; it does not copy any instrument's recordings.
- **Out**: Volume, Pan, Width. Cutoff, Resonance, Filter Env Amt, LFO Amount, Pan, Vib Depth, Width, Tape
  and Hiss follow a change over ~10 ms (Q-Links and morphs never step).
- Picking a kit by hand sets the envelopes its category usually wants (pads swell, keys strike); a saved
  sound keeps its own settings.
- Reverb, delay and chorus come from the sound's FX chain (Live FX).

## Kits and where they come from

Kits live in Live OS's sound library (`live-kit/src/library.rs`): `/storage/mpc-live-os/sounds/sampler/`
(`LIVE_OS_SOUNDS` moves it), shared by every Live Sampler, plus any in the plugin's own `Content/`. Live OS's
**Get sounds** screen (instrument picker > Get sounds) lists the catalogs, plays a one-note preview, gets
kits one after the other and removes them; Live Piano kits (`"kind": "piano"`) go to `sounds/piano/`.
A kit got there is in the panel's KIT list at once.

A catalog (`live-kit/catalog/sounds.json`, built in; the site serves the latest copy at
`/sounds/catalog.json`, and `sounds/sources.txt` adds more addresses) names kits by id. Each is an SFZ
address (its samples are fetched from beside it) or a folder of samples whose file names say their notes
(`live-kit/src/automap.rs`: note, dynamic and take read from names like `Vibes_A4_ff_rr2`), listed in the
catalog or in a `files.json` next to them. A failed download leaves nothing behind and says why.

On packing, notes of one velocity layer are evened out towards the layer's middle level (at most 12 dB
each way: some sets record notes 16 dB apart), then the whole kit is raised or lowered so a key struck at
velocity 100 sits at -16 dBFS RMS (no sample above +6 dBFS). Seen 2026-12-20 (cloud, `demo --flat --mid`,
14 catalog kits, both channels): plucked, mallets, keys, winds and organ within 1.1 dB of each other, the
slow-bowed pads 2-6 dB under them after 2 s (they are still swelling).

A voice that is stolen, or a key struck again, fades out over 6 ms in a spare slot instead of stopping:
no click. Mono and Legato play every layer the key has.

The catalog is made by `live-kit/src/bin/sounds-index.rs` from two CC0 sets by Versilian Studios.
VCSL (Versilian Community Sample Library) comes through the indexes smpldsnds publishes: every set
with at least 3 notes and under 300 MB, the loudest take of its middle note as preview. VSCO 2 CE
(orchestral strings, brass, woodwinds, mallets) comes from its file list (`--vsco`): each folder of
note-named files is a kit, one take per note and dynamic for held sounds, two (round robin) for short
ones. Seen 2026-12-20 (cloud): 137 kits (Winds 46, Strings 21, Mallets 17, Brass 16, Plucked 12,
Keys 11, Organ 7, Pad 6, Percussion 1), about 4.2 GB together. Both sets name most notes an octave
low (`octave_offset` 1); the few named right are listed in the indexer, and it warns about kits whose
pitch it reads otherwise. Seen 2026-12-20 (cloud): every VSCO kit's middle note measured by
autocorrelation and checked against the instrument's real range; 10 VSCO kits built and A4 (or A2)
rendered at 436-444 Hz (110 Hz); their middle keys at velocity 100 within -21.9 to -26.4 dB RMS.
VCSL kits built and pitch checked by ear and FFT: Vibes, Harpsichord French, Ocarina, Xylophone,
Balafon, Tubular Bells.

Only sets whose licence lets anyone share them go in the catalog (CC0, CC-BY with the credit shown).
Not yet: choir (no CC0 set found so far), Freesound.

A `catalog.json` beside the plugin (or `LIVE_SAMPLER_CATALOG`) still works: its kits show in the KIT list
as "Get" and are got from the panel.

## Files

- `src/lib.rs`: the VST2 plugin, its state (`kit=` by name, then the controls), the Live OS panel answers
  and the downloads. Kits from `LIVE_SAMPLER_CONTENT` or `Content/`, then the sound library.
- `dsp/`: the engine and the controls (`params.rs`: 37 controls, indices fixed once released).
- `liveos-panel.json`: the panel (KIT list, KEYS, LFO, FILTER, FILTER ENV, AMP, TAPE, OUT).
- `src/bin/kit-get.rs`: builds catalog kits on a computer: `kit-get ../live-kit/catalog/sounds.json out/ [names]`.
- `dsp/examples/demo.rs`: plays a phrase on kits into a WAV (`--key=69` one note, `--tape`).
- Tests: `cargo test -p live-sampler -p live-sampler-dsp -p live-kit` (the host test fetches a kit from a
  little web server of its own).
