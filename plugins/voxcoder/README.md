# Voxcoder Keys

Status: 2026-12-08. Built and tested in the cloud (native build in our host). Not yet run on the
MPC.

A vocoder you play: sing into the line in, play chords on the keybed. It is
[Voxcoder](https://github.com/tkleisas/voxcoder-vst) by bokontep (free, GPL-3.0-or-later) with
our own VST2 shell around its engine.

## Why a fork

- Reported (upstream README, v0.1.0): Voxcoder ships for the MPC as an arm64 + arm32 VST2
  **effect**. The stock MPC gives effects no MIDI and no sidechain, so its carrier is an internal
  synth that follows the voice's pitch or holds one note. You can't play it from the keys.
  (thediskking.com lists it as "Gen1 only"; the release zip does contain `voxcoder-arm64.so`.)
- Ours: Live OS is our own host, so an instrument can take audio in. `src/VoxcoderKeys.cpp`
  makes it an instrument with two audio inputs: the input is the voice (modulator), and MIDI
  notes play an 8-voice carrier (Voxcoder's own PolyBLEP oscillators, its Wave, Octave, Detune,
  Unison, Sub and Noise) fed into the engine's sidechain-carrier path. Sustain pedal and pitch
  bend (±2) work. Without keys held it is silent, apart from a little of Voxcoder's Sibilance.
- The extra parameter **Play** (last): Keys (default) or Voice, which is the stock Voxcoder
  behaviour (robot voice following your pitch, no keys needed).
- Upstream's engine, parameter table and 8 programs are used unchanged, fetched at a pinned
  commit. Only the shell, `plugin.json` and `ui.json` live here. uid `LvVk`, so it never clashes
  with the stock Voxcoder.

## In Live OS

- A plugin whose `plugin.json` says `"kind": "instrument"` and `"numInputs"` above 0 takes the
  line in (`rig::sounds::takes_line_in`). The brain gives its slot the engine's `LINE_IN_BUS`.
- On a step with such a sound, the line in is not mixed to the master directly
  (`ToRender::LineDirect(false)`): the mic is heard only through the vocoder (use its Mix for
  some dry voice). On every other step the line in goes to the mix as before.
- The vocoder hears the line in one period late, like every plugin host (2.9 ms at 128).
- Wiring (2026-12-08): the vocoder is for gigs where nothing else uses the line in; the mic
  then goes into the line in through a preamp, submixer or DI. Reported (retailer spec sheet): two 1/4" line
  inputs, no mic preamp, so a bare dynamic mic will be very quiet (the Input knob gives +24 dB).
  Voxcoder analyses L+R as mono, so a mic on input 1 alone works.

## Build and test

```sh
ZIG="python3 -m ziglang" plugins/voxcoder/build.sh     # or zig on PATH; SDK_DIR=~/Code/mpc-plugin-builder-sdk
VOXCODER_KEYS_SO=plugins/voxcoder/.build/native/voxcoder-keys.so cargo test -p vst2 --test voxcoder_keys
```

Install: copy `.build/out/Live OS - VST - Voxcoder Keys` into `/storage/VST2 Plugins`, Rescan,
add it as a sound.
