# Basic Keys

Status: 2026-12-09. Built and tested in the cloud (native, in our host). Not yet run on the MPC.

The instrument that ships with Live OS: safe mode plays it, and a tester has a sound before installing
any plugin. Ours from scratch, GPL-3.0-or-later like the rest, so it can go in any package.

- Ours: a two-operator FM electric piano, 16 voices. The modulator sits at the note's pitch and its depth
  falls as the note decays (bright attack, round tail); a short high partial adds the hammer. Low keys
  ring longer than high ones. Sustain pedal, all notes off and all sound off work.
- Parameters: Volume, Tone (FM depth), Decay, Bell, Release. The state is those five values.
- Built with the rest: `tools/spike/build-aarch64.sh` makes `libbasic_keys.so`; `deploy.sh` puts it in
  `/storage/mpc-live-os/live/plugins/Basic Keys/` for safe mode, `tools/release/package.sh` in the
  tester package.
- Tests: `cargo test -p basic-keys` (the sound itself, and the plugin loaded by our host).
- A sampled piano with an openly licensed sample set is still a gap (tester plan, "Plugins in the tester
  build"): it needs a sample set picked.
