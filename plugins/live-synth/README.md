# Live Synth

Status: 2026-12-20, prototype. The synth that ships with Live OS: a generic stage synth that sounds right
from its presets and is quick to program on the Live OS panel with the Q-Links. GPL-3.0-or-later, written from
scratch (no code from other synths).

## Shape

Ours: one oscillator per voice, made rich by unison, rather than several oscillators and a mod matrix. Every
setting is on the panel; nothing hides in menus.

- **Oscillator** (`dsp/src/osc.rs`): a type, a category and a wave, and one **Osc Ctrl** that does the
  obvious thing for each:
  - Analog: Pure (Saw, Square, Triangle, Sine, Noise; Ctrl = drive), Shape (Square: pulse width, Triangle:
    leans to a saw), Sync (Saw, Square; Ctrl = the synced oscillator's pitch), Sub Osc (Ctrl = the octave
    below).
  - Super: seven detuned saws or squares spread left and right; Ctrl = the spread.
  - Wave: single-cycle tables built from harmonics (Organ, Flute, Clarinet, Sax, Strings, Vox, Glass), one
    per octave so nothing aliases; Ctrl blends into the next wave.
  - FM: 2-op or a 3-op chain at ratios ×0.5 to ×7; Ctrl = the depth.
  - Saws and squares carry polyBLEP corrections at each jump.
- **Unison** Off/1/2/3: up to four copies of the voice, detuned and spread in stereo.
- **Pitch**, **Fine**, **Octave**, **Bend Range**; **Voice Mode** Poly (16 voices), Mono, Legato; **Glide**;
  **Vibrato** Off/On (with delay)/Wheel/AfterTouch.
- **Filter**: LP12, LP24, HP, BP (state-variable, trapezoidal), Cutoff, Resonance, Key Track, Drive; its
  own ADSR envelope with a signed amount and velocity.
- **Amp**: ADSR, velocity Off/Light/Full.
- **LFO**: Triangle, Saw, Square, S/H to Pitch, Filter, Osc Ctrl or Amp; free Rate or synced to the song's tempo
  (2 Bars to 1/16, triplets); LFO Key restarts it at the first key after all were up.
- Cutoff, Resonance, Osc Ctrl, Drive, Filter Env Amt, LFO Amount, Pan and Vib Depth follow a change over ~10 ms, so a
  Q-Link turn or a Live OS morph (wheel, aftertouch, pedal) never steps.
- A Voice Mode change (a preset, a turn) lets go of held keys; suspend/resume and CC 120/121/123 reset.
- **Out**: Volume, Pan. A soft clip above -1 dBFS keeps big chords from clipping hard.
- Reverb, delay and chorus come from the sound's FX chain (Live FX), not from the synth.

## Presets

32 classic-inspired sounds across Bass, Lead, Pad, Brass, Strings, Keys, Pluck and FX, plus Init (`dsp/src/presets.rs`).
Each names only what it moves from the defaults, in the panel's own units. Levels are matched: every preset's
demo phrase peaks near -7 dBFS (`examples/demo.rs` prints them). They are also the VST programs.

## Panel

`liveos-panel.json`, look `os`: the SOUND tile opens the preset list; KEYS, OSC, FILTER, AMP, OUT on the
audio path, LFO and FILTER ENV under it. The plugin answers `hello`, `params`, `catalog` (kind `preset`),
`pick` and `osc` (`dsp/src/lib.rs`, `panel_answer`). Category and wave are choices whose names follow the type.

## Code

- `dsp/`: `live-synth-dsp`, the sound, controls and presets (also linked by the panel screenshots).
- `src/lib.rs`: the VST2 plugin around it; state = preset name + every control.
- `cargo run --release -p live-synth-dsp --example demo -- out.wav` plays every preset;
  `-- --bench 16 "Super Pad"` measures.

## Measured

Seen 2026-12-20 (cloud x86, 48 kHz, 16 voices held): Init 0.9 % of one core (11 ns per voice-sample), Super Pad
1.7 %, String Machine (unison 3) 2.1 %, FM E-Piano 2.3 %. Not yet measured on the MPC (A76 was ~2x the cloud for
Live Piano).

## Live playing: what Live OS does around it

Ours: the synth is one timbre on purpose. Layers and splits are Live OS sounds (each its own instance, which costs
little: no samples), with zones, MIDI channels and an aux keyboard. Wheel, aftertouch, pedal and Q-Links reach any
control through Live OS morphs. The arp is Live OS's, per layer. Effects come from the sound's chain. The four Q-Links turn the first row of each
tile's knobs; PAGE flips to the second row where a tile has one.

## Not done

- No sample layer yet (the Live Piano engine could play one).
- No arpeggiator in the synth: Live OS's own arp (per layer, ARP tab) plays it like any sound.
- Sync on Square is not corrected at the restart (some aliasing at high Ctrl).
