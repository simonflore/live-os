// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The engine's real-time audio side: mixes the plugin host slots one period late and conceals
//! missed blocks. Nothing in `render` blocks, allocates, or makes a syscall other than the
//! nonblocking one-byte FIFO write inside `EngineSide::post`.

pub mod alsa;
pub mod balance;
pub mod cgroup;
pub mod conceal;
pub mod delay;
pub mod controls;
pub mod eq;
pub mod keys;
pub mod leds;
pub mod limiter;
pub mod loudness;
pub mod manager;
pub mod midi;
pub mod mix;
pub mod next;
pub mod pcm;
pub mod reverb;
pub mod spectrum;
pub mod ring;
pub mod sampler;
pub mod surface;
pub mod usbin;
pub mod usbout;
pub mod volume;
pub mod warp;

use std::time::Instant;

use hostlink::{Collected, EngineSide, HostState, SlotId};
use vst2::{MidiEvent, MAX_EVENTS};

use conceal::Concealer;

pub use manager::{Adopt, HostLoad, HostManager, Timeouts};

/// What one `render` call cost.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderStats {
    pub engine_ns: u64,
}

struct Slot {
    id: SlotId,
    side: EngineSide,
    buf_l: Vec<f32>,
    buf_r: Vec<f32>,
    concealer: Concealer,
    /// This slot's share of the period, before it is added to the mix.
    mix_l: Vec<f32>,
    mix_r: Vec<f32>,
    /// The peak of `mix_l`/`mix_r` in the last render.
    peak: f32,
    events: [MidiEvent; MAX_EVENTS],
    n_events: usize,
    /// The last render played a real block from this slot.
    last_ready: bool,
    /// Renders where the host was `Running` but its result was missing or late.
    missed: u64,
    /// Of those, the ones heard: the slot's last real block reached the mix above `HEARD`.
    missed_heard: u64,
    /// The peak in the mix of the slot's last real block.
    last_real_peak: f32,
    nonfinite: u64,
    /// The peak of its sound before its level (`slot_pre_peak`).
    pre_peak: f32,
    /// This slot's level in the mix, and where it is ramping to (a layer's level and mute).
    gain: f32,
    gain_target: f32,
    /// Its sends to the buses, as gains, and where they ramp to.
    send: [f32; BUSES],
    send_target: [f32; BUSES],
    /// The bus an FX host on this slot takes as its audio in.
    input: Option<usize>,
    /// A gain on the sound itself, before its level and its sends (the expression pedal), and
    /// where it ramps to.
    trim: f32,
    trim_target: f32,
}

/// The built-in FX units the slots send to, on the first buses: 0 reverb, 1 delay. They are
/// rendered by the caller after the master gain (`fx_bus`).
pub const FX_UNITS: usize = 2;
/// The buses: the built-in units', then those FX hosts take as audio in (`set_slot_input`),
/// before the master gain.
pub const BUSES: usize = 32;
/// The line in as a bus no slot sends to: a slot that takes it (`set_slot_input`) hears the codec's
/// input as set by `set_line_in` (a vocoder's voice). Ours (2026-12-08).
pub const LINE_IN_BUS: usize = BUSES;
/// The USB audio input (`usbin`) as another bus no slot sends to, set by `set_usb_in`. Ours
/// (2026-12-09).
pub const USB_IN_BUS: usize = BUSES + 1;
/// A slot's level in the mix above which a gap in it is heard: -60 dBFS.
const HEARD: f32 = 0.001;

pub struct Engine {
    block: usize,
    /// The render number: job `k` is posted this period and collected the next.
    k: u64,
    slots: Vec<Slot>,
    /// The master gain applied to the mix this sample, and where it is ramping to.
    gain: f32,
    gain_target: f32,
    /// The sum of every slot's sends this period, per FX unit, left and right, after the master
    /// gain: what the FX units take (`fx_bus`).
    bus: [[Vec<f32>; 2]; BUSES],
    /// The line in this period (`set_line_in`), for slots that take `LINE_IN_BUS`.
    line: [Vec<f32>; 2],
    /// The USB input this period (`set_usb_in`), for slots that take `USB_IN_BUS`.
    usb: [Vec<f32>; 2],
}

impl Engine {
    /// `block` is the period length in frames (at most `hostlink::region::MAX_BLOCK`).
    pub fn new(block: u32) -> Engine {
        assert!(block as usize <= hostlink::region::MAX_BLOCK && block > 0, "bad block size {block}");
        let start = volume::db_to_gain(volume::START_GAIN_DB);
        let b = block as usize;
        let bus = std::array::from_fn(|_| [vec![0.0; b], vec![0.0; b]]);
        let line = [vec![0.0; b], vec![0.0; b]];
        let usb = [vec![0.0; b], vec![0.0; b]];
        Engine { block: b, k: 0, slots: Vec::new(), gain: start, gain_target: start, bus, line, usb }
    }

    /// Adds a slot. Called before the audio loop starts; slots never change afterwards.
    pub fn attach(&mut self, slot: SlotId, side: EngineSide) {
        self.slots.push(Slot {
            id: slot,
            side,
            buf_l: vec![0.0; self.block],
            buf_r: vec![0.0; self.block],
            concealer: Concealer::new(self.block),
            mix_l: vec![0.0; self.block],
            mix_r: vec![0.0; self.block],
            peak: 0.0,
            events: [MidiEvent { delta_frames: 0, data: [0; 3] }; MAX_EVENTS],
            n_events: 0,
            last_ready: false,
            missed: 0,
            missed_heard: 0,
            last_real_peak: 0.0,
            nonfinite: 0,
            pre_peak: 0.0,
            gain: 1.0,
            gain_target: 1.0,
            send: [0.0; BUSES],
            send_target: [0.0; BUSES],
            trim: 1.0,
            trim_target: 1.0,
            input: None,
        });
    }

    /// Queues an event for the next period's job. Beyond `MAX_EVENTS` per slot per period the
    /// extra events are dropped; so are events for an unknown slot.
    pub fn queue(&mut self, slot: SlotId, ev: MidiEvent) {
        if let Some(s) = self.slots.iter_mut().find(|s| s.id == slot) {
            if s.n_events < MAX_EVENTS {
                s.events[s.n_events] = ev;
                s.n_events += 1;
            }
        }
    }

    /// Number of attached slots, in `attach` order.
    pub fn slot_count(&self) -> usize {
        self.slots.len()
    }

    /// Whether the last `render` played a real block from the `i`th attached slot (false for a
    /// miss, a host that is not running, and before the first collect). No allocation.
    pub fn last_ready(&self, i: usize) -> bool {
        self.slots.get(i).is_some_and(|s| s.last_ready)
    }

    /// How many renders so far found the `i`th slot's host running but its block missing:
    /// `Collected::Missed` counted on the engine side.
    pub fn missed(&self, i: usize) -> u64 {
        self.slots.get(i).map_or(0, |s| s.missed)
    }

    /// Of `missed`, the blocks missed while the slot was sounding (its last real block reached
    /// the mix above -60 dBFS): the gaps one can hear. A host that is silent, muted or not playing
    /// (loaded ahead, a song left) misses blocks no one hears.
    pub fn missed_heard(&self, i: usize) -> u64 {
        self.slots.get(i).map_or(0, |s| s.missed_heard)
    }

    /// Blocks from slot `i` that held a NaN or an infinity and were played as a miss.
    pub fn nonfinite(&self, i: usize) -> u64 {
        self.slots.get(i).map_or(0, |s| s.nonfinite)
    }

    /// The peak absolute sample of the `i`th slot's contribution in the last `render`, after
    /// concealment (0 for no such slot). No allocation.
    pub fn slot_peak(&self, i: usize) -> f32 {
        self.slots.get(i).map_or(0.0, |s| s.peak)
    }

    /// The peak of the `i`th slot's sound in the last `render` before its level (after its
    /// expression trim): what the plugin plays, also when its level is 0 because the sound goes
    /// only into its own chain or the racks. No allocation.
    pub fn slot_pre_peak(&self, i: usize) -> f32 {
        self.slots.get(i).map_or(0.0, |s| s.pre_peak)
    }

    /// The `i`th slot's contribution in the last `render`, after its level and before the master
    /// gain (empty for no such slot). No allocation.
    pub fn slot_mix(&self, i: usize) -> (&[f32], &[f32]) {
        self.slots.get(i).map_or((&[][..], &[][..]), |s| (&s.mix_l[..], &s.mix_r[..]))
    }

    /// Sets the level the `i`th slot ramps to in the mix (1.0 = as the plugin plays). No allocation.
    pub fn set_slot_gain(&mut self, i: usize, gain: f32) {
        if !gain.is_finite() {
            return;
        }
        if let Some(s) = self.slots.get_mut(i) {
            s.gain_target = gain.max(0.0);
        }
    }

    /// Sets how much of the `i`th slot goes to each FX unit (gains, 0 = none, before the slot's
    /// own level). No allocation.
    pub fn set_slot_sends(&mut self, i: usize, sends: [f32; FX_UNITS]) {
        if let Some(s) = self.slots.get_mut(i) {
            for (u, g) in sends.into_iter().enumerate() {
                if g.is_finite() {
                    s.send_target[u] = g.max(0.0);
                }
            }
        }
    }

    /// Sets the gain on the `i`th slot's sound before its level and sends (the expression
    /// pedal), ramped like the level. No allocation.
    pub fn set_slot_trim(&mut self, i: usize, trim: f32) {
        if !trim.is_finite() {
            return;
        }
        if let Some(s) = self.slots.get_mut(i) {
            s.trim_target = trim.max(0.0);
        }
    }

    /// Sets how much of the `i`th slot goes to `bus` (a gain, 0 = none). No allocation.
    pub fn set_slot_send(&mut self, i: usize, bus: usize, gain: f32) {
        if !gain.is_finite() {
            return;
        }
        if let Some(s) = self.slots.get_mut(i).filter(|_| bus < BUSES) {
            s.send_target[bus] = gain.max(0.0);
        }
    }

    /// Atomically moves slot `i`'s send (both current value and target) from `from` to `to`, with
    /// no ramp dip or cross-bus splash. Used on the same block as `set_slot_input` when a ringing
    /// sound's rack or FX unit moves to a tail bus. No allocation.
    pub fn move_slot_send(&mut self, i: usize, from: usize, to: usize) {
        if from == to || from >= BUSES || to >= BUSES {
            return;
        }
        if let Some(s) = self.slots.get_mut(i) {
            s.send[to] += s.send[from];
            s.send[from] = 0.0;
            s.send_target[to] += s.send_target[from];
            s.send_target[from] = 0.0;
        }
    }

    /// Makes the `i`th slot an FX host that takes `bus` as its audio in (None: an instrument,
    /// no audio in). Its job for a period carries what was sent to the bus that period, so it
    /// plays one period after the sound it processes. No allocation.
    pub fn set_slot_input(&mut self, i: usize, bus: Option<usize>) {
        if let Some(s) = self.slots.get_mut(i) {
            s.input = bus.filter(|&b| b < BUSES || b == LINE_IN_BUS || b == USB_IN_BUS);
        }
    }

    /// The line in for the next `render`, for the slots that take `LINE_IN_BUS`. Shorter input
    /// is padded with silence. Kept until set again. No allocation.
    pub fn set_line_in(&mut self, l: &[f32], r: &[f32]) {
        for (dst, src) in self.line.iter_mut().zip([l, r]) {
            let n = src.len().min(dst.len());
            dst[..n].copy_from_slice(&src[..n]);
            dst[n..].fill(0.0);
        }
    }

    /// The USB input for the next `render`, for the slots that take `USB_IN_BUS` (as `set_line_in`).
    pub fn set_usb_in(&mut self, l: &[f32], r: &[f32]) {
        for (dst, src) in self.usb.iter_mut().zip([l, r]) {
            let n = src.len().min(dst.len());
            dst[..n].copy_from_slice(&src[..n]);
            dst[n..].fill(0.0);
        }
    }

    /// What the slots sent to FX unit `unit` in the last render, left and right.
    pub fn fx_bus(&self, unit: usize) -> (&[f32], &[f32]) {
        let [l, r] = &self.bus[unit];
        (l, r)
    }

    /// The reverb's and the delay's buses, to add to after `render` (the sampler's sends).
    pub fn fx_buses_mut(&mut self) -> [(&mut [f32], &mut [f32]); 2] {
        let (a, b) = self.bus.split_at_mut(1);
        let [l0, r0] = &mut a[0];
        let [l1, r1] = &mut b[0];
        [(l0.as_mut_slice(), r0.as_mut_slice()), (l1.as_mut_slice(), r1.as_mut_slice())]
    }

    /// Sets the master gain the mix ramps to (see `volume`). No allocation.
    pub fn set_volume(&mut self, gain: f32) {
        if !gain.is_finite() {
            return;
        }
        self.gain_target = gain.max(0.0);
    }

    /// Sets the master gain at once, without a ramp: for set-up before any sound plays.
    pub fn set_volume_now(&mut self, gain: f32) {
        if !gain.is_finite() {
            return;
        }
        self.set_volume(gain);
        self.gain = self.gain_target;
    }

    /// The master gain as applied to the last sample rendered.
    pub fn volume(&self) -> f32 {
        self.gain
    }

    /// Renders one period: plays job `k - 1` from every slot (concealing a miss), then posts job
    /// `k`, and applies the master gain. `out_l` and `out_r` are `block` frames long; they are
    /// overwritten.
    pub fn render(&mut self, out_l: &mut [f32], out_r: &mut [f32]) -> RenderStats {
        let t0 = Instant::now();
        out_l.fill(0.0);
        out_r.fill(0.0);
        for [l, r] in &mut self.bus {
            l.fill(0.0);
            r.fill(0.0);
        }
        let n = out_l.len().min(out_r.len()).min(self.block);
        let k = self.k;
        for s in &mut self.slots {
            let running = s.side.state() == HostState::Running;
            // Nothing was posted before job 0, so the first render has nothing to play or conceal.
            if k > 0 {
                let collected = running
                    && matches!(s.side.collect(k - 1, &mut s.buf_l, &mut s.buf_r), Collected::Ready { .. });
                // A block with a NaN or an infinity counts as a miss: one such sample would stay in
                // the reverb, delay and EQ feedback for good and silence the whole output.
                let ready = collected && finite(&s.buf_l) && finite(&s.buf_r);
                if collected && !ready {
                    s.nonfinite += 1;
                }
                s.last_ready = ready;
                if running && !ready {
                    s.missed += 1;
                    // A slot whose gain and sends (current and target) are all zero cannot reach
                    // the mix or any bus, so a miss while muted (e.g. a recycled spare during
                    // SetState) is never heard.
                    let audible = s.gain > 0.0
                        || s.gain_target > 0.0
                        || s.send.iter().any(|&g| g > 0.0)
                        || s.send_target.iter().any(|&g| g > 0.0);
                    if audible && s.last_real_peak > HEARD {
                        s.missed_heard += 1;
                    }
                }
                let got = if ready { Some((&s.buf_l[..], &s.buf_r[..])) } else { None };
                s.mix_l.fill(0.0);
                s.mix_r.fill(0.0);
                s.concealer.apply(got, &mut s.mix_l, &mut s.mix_r);
                let mut peak = 0.0f32;
                let mut send_peak = 0.0f32;
                let mut pre_peak = 0.0f32;
                // A slot that produced silence last block cannot click if its gain, trim and sends
                // snap to their targets before the first sample of this block: newly entered songs
                // and swapped-in spare racks start at full level instead of fading in over 50 ms.
                if s.pre_peak == 0.0 {
                    s.gain = s.gain_target;
                    s.trim = s.trim_target;
                    s.send = s.send_target;
                }
                let step = 1.0 / volume::RAMP_FRAMES as f32;
                for i in 0..n {
                    let d = s.gain_target - s.gain;
                    s.gain = if d.abs() <= step { s.gain_target } else { s.gain + step.copysign(d) };
                    // Sends take the sound before its level, so an insert (level 0, send 1) works;
                    // the brain scales a send by the layer's level where it should follow it.
                    let d = s.trim_target - s.trim;
                    s.trim = if d.abs() <= step { s.trim_target } else { s.trim + step.copysign(d) };
                    s.mix_l[i] *= s.trim;
                    s.mix_r[i] *= s.trim;
                    let (dry_l, dry_r) = (s.mix_l[i], s.mix_r[i]);
                    pre_peak = pre_peak.max(dry_l.abs()).max(dry_r.abs());
                    s.mix_l[i] *= s.gain;
                    s.mix_r[i] *= s.gain;
                    out_l[i] += s.mix_l[i];
                    out_r[i] += s.mix_r[i];
                    for u in 0..BUSES {
                        if s.send[u] == 0.0 && s.send_target[u] == 0.0 {
                            continue;
                        }
                        let d = s.send_target[u] - s.send[u];
                        s.send[u] = if d.abs() <= step { s.send_target[u] } else { s.send[u] + step.copysign(d) };
                        if s.send[u] != 0.0 {
                            let sl = dry_l * s.send[u];
                            let sr = dry_r * s.send[u];
                            self.bus[u][0][i] += sl;
                            self.bus[u][1][i] += sr;
                            send_peak = send_peak.max(sl.abs()).max(sr.abs());
                        }
                    }
                    peak = peak.max(s.mix_l[i].abs()).max(s.mix_r[i].abs());
                }
                s.peak = peak;
                s.pre_peak = pre_peak;
                if ready {
                    // Include bus sends so racks_only instruments (gain 0, send > 0) also report
                    // real heard misses when they stall.
                    s.last_real_peak = peak.max(send_peak);
                }
            }
        }
        // Posted every period so a restarted host picks up from `k`. While the host is not
        // running the job is empty and the untaken events of earlier jobs are dropped too
        // (`post_empty`): hostlink would otherwise carry them forward, and a note-on from the
        // last periods before a crash or stall would reach the restarted host after its
        // note-off was dropped here, and stick. The restarted sound starts with no notes.
        // An FX host's job carries its bus as this period summed it, before the master gain.
        for s in &mut self.slots {
            let running = s.side.state() == HostState::Running;
            match (running, s.input) {
                (true, Some(LINE_IN_BUS)) => s.side.post_audio(k, &s.events[..s.n_events], &self.line[0], &self.line[1]),
                (true, Some(USB_IN_BUS)) => s.side.post_audio(k, &s.events[..s.n_events], &self.usb[0], &self.usb[1]),
                (true, Some(b)) => s.side.post_audio(k, &s.events[..s.n_events], &self.bus[b][0], &self.bus[b][1]),
                (true, None) => s.side.post(k, &s.events[..s.n_events]),
                (false, _) => s.side.post_empty(k),
            }
            s.n_events = 0;
        }
        let step = 1.0 / volume::RAMP_FRAMES as f32;
        for i in 0..n {
            let d = self.gain_target - self.gain;
            self.gain = if d.abs() <= step { self.gain_target } else { self.gain + step.copysign(d) };
            out_l[i] *= self.gain;
            out_r[i] *= self.gain;
            for [l, r] in &mut self.bus[..FX_UNITS] {
                l[i] *= self.gain;
                r[i] *= self.gain;
            }
        }
        self.k += 1;
        RenderStats { engine_ns: t0.elapsed().as_nanos() as u64 }
    }
}

/// True when every sample is a finite number, with no branch per sample: `x - x` is 0 for a
/// finite sample and NaN for a NaN or an infinity, and a NaN anywhere makes the sum NaN.
fn finite(b: &[f32]) -> bool {
    b.iter().fold(0.0f32, |a, &x| a + (x - x)).is_finite()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_finite_volume_is_ignored_and_mismatched_render_slices_do_not_panic() {
        let mut e = Engine::new(64);
        e.set_volume_now(0.5);
        assert_eq!(e.volume(), 0.5);
        e.set_volume(f32::NAN);
        e.set_volume(f32::INFINITY);
        e.set_volume_now(f32::NAN);
        e.set_volume_now(f32::NEG_INFINITY);
        assert_eq!(e.volume(), 0.5);

        // Oversized and mismatched output slices must not panic.
        let (mut l, mut r) = (vec![1.0; 128], vec![1.0; 32]);
        e.render(&mut l, &mut r);
        assert!(l.iter().chain(&r).all(|v| v.is_finite()));
    }
}
