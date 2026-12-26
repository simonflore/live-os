// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Routes the keybed to the layers (slots) of the current step, so a step change is gapless.
//!
//! Ours (spec, On stage): held notes, a held sustain pedal and held controllers stay with the old
//! sound until released; a new sound starts from where the wheel and bend are now, and with the
//! pedal down when it is held through the change (2026-12-14), so one lift ends both. A note-off
//! goes to the slots that got the note-on, whatever step is current by then. Nothing here
//! allocates after `Router::new`.

/// Slots are bits of a `u64`, by slot index.
pub const MAX_SLOTS: usize = 64;

pub struct Router {
    steps: Vec<u64>,
    step: usize,
    /// Per channel and note: the slots holding that note.
    held: [[u64; 128]; 16],
    /// Per channel: the slots that got a sustain-down not yet released.
    sustained: [u64; 16],
    /// Per channel: the pedal is down (CC 64 at 64 or more). Only the press marks slots, so a
    /// continuous pedal's values while held go to the slots it was pressed for.
    pedal_down: [bool; 16],
    /// Per channel: the pedal's last value, given to new slots while it is down.
    pedal_value: [u8; 16],
    /// Per channel: the slots whose last pedal value was a half one (1 to 63). They get every
    /// value below 64 until a 0, whatever step is current, so a step change never leaves an old
    /// sound half-damped.
    half: [u64; 16],
    bend: [Option<[u8; 2]>; 16],
    cc1: [Option<u8>; 16],
    cc11: [Option<u8>; 16],
    /// Slots that have been current through `set_current`, for panic.
    known: u64,
    /// Slots silenced externally (`forget_slot`) since they were last made current, so a
    /// subsequent `set_current` containing the same slot re-sends held sustain and controllers.
    silenced: u64,
    /// Channels that have received notes or sustain since the last panic, for panic.
    used_channels: u16,
}

impl Router {
    /// `steps` hold slot indices; step 0 is current. Panics on no steps, an empty step or a slot
    /// index of 64 or more.
    pub fn new(steps: &[Vec<usize>]) -> Router {
        assert!(!steps.is_empty(), "no steps");
        let steps = steps
            .iter()
            .enumerate()
            .map(|(i, st)| {
                assert!(!st.is_empty(), "step {i} has no slots");
                st.iter().fold(0u64, |m, &s| {
                    assert!(s < MAX_SLOTS, "slot {s} in step {i}: at most {MAX_SLOTS} slots");
                    m | 1 << s
                })
            })
            .collect();
        Router {
            steps,
            step: 0,
            held: [[0; 128]; 16],
            sustained: [0; 16],
            pedal_down: [false; 16],
            pedal_value: [0; 16],
            half: [0; 16],
            bend: [None; 16],
            cc1: [None; 16],
            cc11: [None; 16],
            known: 0,
            silenced: 0,
            used_channels: 0,
        }
    }

    fn current(&self) -> u64 {
        self.steps[self.step]
    }

    /// Slots still sounding on `ch`: holding a note or the pedal.
    fn ringing(&self, ch: usize) -> u64 {
        self.held[ch].iter().fold(self.sustained[ch], |m, &h| m | h)
    }

    pub fn step(&self) -> usize {
        self.step
    }

    /// Every slot still sounding from these keys: a held note or a held sustain pedal, on any
    /// channel. The brain keeps those in the mix after a song change (`Brain::quiet_idle`).
    pub fn held_mask(&self) -> u64 {
        (0..16).fold(0, |m, ch| if self.used_channels & (1 << ch) == 0 { m } else { m | self.ringing(ch) })
    }

    /// Sends `msg` to its target slots through `out`, once per slot, in ascending slot order.
    pub fn route(&mut self, msg: [u8; 3], out: &mut impl FnMut(usize, [u8; 3])) {
        let ch = (msg[0] & 0x0F) as usize;
        let n = (msg[1] & 0x7F) as usize;
        let cur = self.current();
        let to = match msg[0] & 0xF0 {
            0x90 if msg[2] > 0 => {
                self.used_channels |= 1 << ch;
                self.held[ch][n] |= cur;
                cur
            }
            0x80 | 0x90 => {
                let h = std::mem::take(&mut self.held[ch][n]);
                if h == 0 { cur } else { h }
            }
            0xA0 => self.held[ch][n],
            0xB0 if n == 64 => {
                self.used_channels |= 1 << ch;
                self.pedal_value[ch] = msg[2];
                match (msg[2] >= 64, self.pedal_down[ch]) {
                    (true, false) => {
                        let held_now = self.held[ch].iter().fold(0u64, |m, &h| m | h);
                        let to = cur | held_now;
                        self.pedal_down[ch] = true;
                        self.sustained[ch] = to;
                        to
                    }
                    (true, true) => self.sustained[ch],
                    (false, down) => {
                        self.pedal_down[ch] = false;
                        let released = if down { std::mem::take(&mut self.sustained[ch]) } else { 0 };
                        let to = released | cur | self.half[ch];
                        self.half[ch] = if msg[2] > 0 { to } else { 0 };
                        to
                    }
                }
            }
            0xB0 | 0xD0 | 0xE0 => {
                match (msg[0] & 0xF0, n) {
                    (0xE0, _) => self.bend[ch] = Some([msg[1], msg[2]]),
                    (0xB0, 1) => self.cc1[ch] = Some(msg[2]),
                    (0xB0, 11) => self.cc11[ch] = Some(msg[2]),
                    _ => {}
                }
                cur | self.ringing(ch)
            }
            _ => 0,
        };
        send(to, msg, out);
    }

    /// A router whose current slots are set from outside (`set_current`): the live engine decides
    /// the step, the router only keeps held notes and pedals with the sounds that got them.
    pub fn live() -> Router {
        let mut r = Router::new(&[vec![0]]);
        r.steps[0] = 0;
        r
    }

    /// Forgets held notes and sustain for one slot that was silenced externally
    /// (`ToRender::Silence`), and marks it so a following `set_current` that keeps this slot
    /// current re-sends any held sustain pedal and controllers.
    pub fn forget_slot(&mut self, slot: usize) {
        if slot >= MAX_SLOTS {
            return;
        }
        let bit = 1u64 << slot;
        let keep = !bit;
        for ch in 0..16 {
            for h in &mut self.held[ch] {
                *h &= keep;
            }
            self.sustained[ch] &= keep;
            self.half[ch] &= keep;
        }
        self.silenced |= bit;
    }

    /// Makes `mask` the current slots, as a step change: held notes and a held pedal stay with the
    /// slots that got them; slots new to the keys (or silenced since last made current) get the
    /// current bend, mod wheel and expression, and the sustain pedal when it is down.
    /// Panic reaches every slot that has been current since.
    pub fn set_current(&mut self, mask: u64, out: &mut impl FnMut(usize, [u8; 3])) {
        let fresh = mask & (!self.current() | self.silenced);
        self.silenced &= !mask;
        self.known |= mask;
        self.steps[self.step] = mask;
        self.send_controllers(fresh, out);
    }

    fn send_controllers(&mut self, fresh: u64, out: &mut impl FnMut(usize, [u8; 3])) {
        for ch in 0..16u8 {
            let c = ch as usize;
            if let Some([lsb, msb]) = self.bend[c] {
                send(fresh, [0xE0 | ch, lsb, msb], out);
            }
            if let Some(v) = self.cc1[c] {
                send(fresh, [0xB0 | ch, 1, v], out);
            }
            if let Some(v) = self.cc11[c] {
                send(fresh, [0xB0 | ch, 11, v], out);
            }
            if self.pedal_down[c] {
                send(fresh, [0xB0 | ch, 64, self.pedal_value[c].max(64)], out);
                self.sustained[c] |= fresh;
            }
        }
    }

    /// Moves to the next step and sends the new slots the current bend, mod wheel, expression and
    /// a held sustain pedal.
    /// Past the last step it does nothing and returns false.
    pub fn next(&mut self, out: &mut impl FnMut(usize, [u8; 3])) -> bool {
        if self.step + 1 >= self.steps.len() {
            return false;
        }
        let fresh = self.steps[self.step + 1] & !self.current();
        self.step += 1;
        self.send_controllers(fresh, out);
        true
    }

    /// Panic (spec: "all notes off on every live sound, tails included"): sends sustain off, all
    /// notes off and all sound off on every active/used channel (plus channel 16) to every slot
    /// of any step, slot by slot, and forgets held notes and the pedal. The step and the wheel
    /// and bend values are kept.
    pub fn panic(&mut self, out: &mut impl FnMut(usize, [u8; 3])) {
        let mut channels = self.used_channels | (1 << 15);
        for ch in 0..16 {
            if self.pedal_down[ch]
                || self.sustained[ch] != 0
                || self.half[ch] != 0
                || self.held[ch].iter().any(|&h| h != 0)
            {
                channels |= 1 << ch;
            }
        }
        let mut all = self.steps.iter().fold(self.known, |m, &s| m | s);
        while all != 0 {
            let s = all.trailing_zeros() as usize;
            let mut chs = channels;
            while chs != 0 {
                let ch = chs.trailing_zeros() as u8;
                for m in [[0xB0 | ch, 64, 0], [0xB0 | ch, 123, 0], [0xB0 | ch, 120, 0]] {
                    out(s, m);
                }
                chs &= chs - 1;
            }
            all &= all - 1;
        }
        self.held = [[0; 128]; 16];
        self.sustained = [0; 16];
        self.pedal_down = [false; 16];
        self.half = [0; 16];
        self.silenced = 0;
        self.used_channels = 0;
    }
}

fn send(mut mask: u64, msg: [u8; 3], out: &mut impl FnMut(usize, [u8; 3])) {
    while mask != 0 {
        let s = mask.trailing_zeros() as usize;
        out(s, msg);
        mask &= mask - 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Sent = Vec<(usize, [u8; 3])>;

    fn run(r: &mut Router, m: [u8; 3]) -> Sent {
        let mut v = Vec::new();
        r.route(m, &mut |s, m| v.push((s, m)));
        v
    }

    fn nxt(r: &mut Router) -> (bool, Sent) {
        let mut v = Vec::new();
        let ok = r.next(&mut |s, m| v.push((s, m)));
        (ok, v)
    }

    fn two() -> Router {
        Router::new(&[vec![0], vec![1]])
    }

    const ON60: [u8; 3] = [0x90, 60, 100];
    const OFF60: [u8; 3] = [0x80, 60, 0];
    const ON64: [u8; 3] = [0x90, 64, 100];
    const OFF64: [u8; 3] = [0x80, 64, 0];

    #[test]
    fn note_on_goes_to_the_current_step_and_off_follows_it_across_a_change() {
        let mut r = two();
        assert_eq!(run(&mut r, ON60), vec![(0, ON60)]);
        assert_eq!(nxt(&mut r), (true, vec![]));
        assert_eq!(run(&mut r, ON64), vec![(1, ON64)]);
        assert_eq!(run(&mut r, OFF60), vec![(0, OFF60)]);
        assert_eq!(run(&mut r, OFF64), vec![(1, OFF64)]);
    }

    #[test]
    fn held_mask_keeps_the_old_slots_while_keys_or_the_pedal_hold_them() {
        let mut r = Router::live();
        let mut v = Vec::new();
        r.set_current(0b01, &mut |s, m| v.push((s, m)));
        run(&mut r, ON60);
        r.set_current(0b10, &mut |s, m| v.push((s, m)));
        assert_eq!(r.held_mask(), 0b01, "the old slot rings with the held key");
        // Pressing the pedal while the old key is still physically held catches it too.
        assert_eq!(run(&mut r, [0xB0, 64, 127]), vec![(0, [0xB0, 64, 127]), (1, [0xB0, 64, 127])]);
        run(&mut r, OFF60);
        assert_eq!(r.held_mask(), 0b11, "pedal caught the still-held old key and also sustains the new slot");
        assert_eq!(run(&mut r, [0xB0, 64, 0]), vec![(0, [0xB0, 64, 0]), (1, [0xB0, 64, 0])]);
        assert_eq!(r.held_mask(), 0, "pedal up: nothing held");
    }

    #[test]
    fn pedal_pressed_after_old_key_released_holds_only_new_step() {
        let mut r = Router::live();
        let mut v = Vec::new();
        r.set_current(0b01, &mut |s, m| v.push((s, m)));
        run(&mut r, ON60);
        r.set_current(0b10, &mut |s, m| v.push((s, m)));
        run(&mut r, OFF60);
        assert_eq!(run(&mut r, [0xB0, 64, 127]), vec![(1, [0xB0, 64, 127])]);
        assert_eq!(r.held_mask(), 0b10, "old key was already released before pedal press");
        run(&mut r, [0xB0, 64, 0]);
        assert_eq!(r.held_mask(), 0);
    }

    #[test]
    fn forget_slot_clears_held_and_rearms_sustain_when_shared_slot_stays_current() {
        let mut r = Router::live();
        let mut v = Vec::new();
        r.set_current(0b01, &mut |s, m| v.push((s, m)));
        run(&mut r, ON60);
        run(&mut r, [0xB0, 64, 127]);
        assert_eq!(r.held_mask(), 0b01);
        // External Silence on a shared slot (e.g. cut_held / cut_shared_held): Router forgets
        // its old note/sustain, and keeping slot 0 in the next set_current re-sends held CC 64.
        r.forget_slot(0);
        assert_eq!(r.held_mask(), 0);
        v.clear();
        r.set_current(0b01, &mut |s, m| v.push((s, m)));
        assert_eq!(v, vec![(0, [0xB0, 64, 127])], "shared slot regains held sustain after silence");
        assert_eq!(r.held_mask(), 0b01);
        assert_eq!(run(&mut r, [0xB0, 64, 0]), vec![(0, [0xB0, 64, 0])]);
        assert_eq!(r.held_mask(), 0);
    }

    #[test]
    fn live_router_follows_set_current_and_keeps_held_notes() {
        let mut r = Router::live();
        assert_eq!(run(&mut r, ON60), vec![], "nothing is current yet");
        let mut v = Vec::new();
        r.set_current(0b011, &mut |s, m| v.push((s, m)));
        assert_eq!(run(&mut r, ON60), vec![(0, ON60), (1, ON60)]);
        run(&mut r, [0xBF, 1, 90]);
        let mut v = Vec::new();
        r.set_current(0b110, &mut |s, m| v.push((s, m)));
        assert_eq!(v, vec![(2, [0xBF, 1, 90])], "only the new slot gets the mod wheel");
        assert_eq!(run(&mut r, OFF60), vec![(0, OFF60), (1, OFF60)], "the off follows the on");
        let mut v = Vec::new();
        r.panic(&mut |s, _| v.push(s));
        v.dedup();
        assert_eq!(v, vec![0, 1, 2], "panic reaches every slot that was current");
    }

    #[test]
    fn velocity_zero_is_a_note_off() {
        let mut r = two();
        run(&mut r, ON60);
        nxt(&mut r);
        assert_eq!(run(&mut r, [0x90, 60, 0]), vec![(0, [0x90, 60, 0])]);
        // Released: a second off goes to the current step.
        assert_eq!(run(&mut r, [0x90, 60, 0]), vec![(1, [0x90, 60, 0])]);
    }

    #[test]
    fn sustain_held_across_a_change_holds_the_old_step_and_sustains_the_new_one() {
        // Ours (2026-12-14): with the pedal down through a change, the old sound keeps
        // ringing and the new one is sustained too, as on a stage keyboard; one lift ends both.
        let mut r = two();
        let down = [0xB0, 64, 127];
        let up = [0xB0, 64, 0];
        assert_eq!(run(&mut r, down), vec![(0, down)]);
        assert_eq!(nxt(&mut r), (true, vec![(1, down)]), "the new step is told the pedal is down");
        assert_eq!(run(&mut r, ON60), vec![(1, ON60)]);
        assert_eq!(run(&mut r, up), vec![(0, up), (1, up)]);
        assert_eq!(run(&mut r, down), vec![(1, down)]);
    }

    #[test]
    fn a_live_router_tells_new_slots_the_pedal_is_down() {
        let mut r = Router::live();
        let mut v = Vec::new();
        r.set_current(0b01, &mut |s, m| v.push((s, m)));
        run(&mut r, [0xB0, 64, 127]);
        v.clear();
        r.set_current(0b10, &mut |s, m| v.push((s, m)));
        assert_eq!(v, vec![(1, [0xB0, 64, 127])]);
        assert_eq!(run(&mut r, [0xB0, 64, 0]), vec![(0, [0xB0, 64, 0]), (1, [0xB0, 64, 0])]);
        // Pedal up at the change: nothing about sustain goes to the new slots.
        v.clear();
        r.set_current(0b100, &mut |s, m| v.push((s, m)));
        assert!(v.is_empty(), "{v:?}");
    }

    #[test]
    fn controllers_reach_the_current_step_and_ringing_slots() {
        let mut r = two();
        let bend = [0xE0, 0, 80];
        run(&mut r, ON60);
        nxt(&mut r);
        assert_eq!(run(&mut r, bend), vec![(0, bend), (1, bend)]);
        run(&mut r, OFF60);
        assert_eq!(run(&mut r, bend), vec![(1, bend)]);
    }

    #[test]
    fn a_new_step_starts_from_the_current_wheel_and_bend() {
        let mut r = two();
        run(&mut r, [0xB0, 1, 90]);
        run(&mut r, [0xEF, 0, 70]);
        assert_eq!(nxt(&mut r), (true, vec![(1, [0xB0, 1, 90]), (1, [0xEF, 0, 70])]));
    }

    #[test]
    fn rapid_changes_send_the_release_only_where_the_note_went() {
        let mut r = Router::new(&[vec![0], vec![1], vec![2]]);
        run(&mut r, ON60);
        assert_eq!(nxt(&mut r), (true, vec![]));
        assert_eq!(nxt(&mut r), (true, vec![]));
        assert_eq!(run(&mut r, OFF60), vec![(0, OFF60)]);
    }

    #[test]
    fn retrigger_on_new_step_is_released_on_both() {
        let mut r = two();
        run(&mut r, ON60);
        nxt(&mut r);
        assert_eq!(run(&mut r, ON60), vec![(1, ON60)]);
        assert_eq!(run(&mut r, OFF60), vec![(0, OFF60), (1, OFF60)]);
    }

    #[test]
    fn shared_layer_gets_one_note_off() {
        let mut r = Router::new(&[vec![0, 1], vec![1, 2]]);
        assert_eq!(run(&mut r, ON60), vec![(0, ON60), (1, ON60)]);
        run(&mut r, [0xB0, 1, 50]);
        // Slot 1 was in the old step: only slot 2 catches up.
        assert_eq!(nxt(&mut r), (true, vec![(2, [0xB0, 1, 50])]));
        assert_eq!(run(&mut r, OFF60), vec![(0, OFF60), (1, OFF60)]);
    }

    #[test]
    fn next_past_the_last_step_does_nothing() {
        let mut r = two();
        run(&mut r, [0xB0, 1, 90]);
        assert!(nxt(&mut r).0);
        assert_eq!(nxt(&mut r), (false, vec![]));
        assert_eq!(r.step(), 1);
    }

    #[test]
    fn channels_are_separate() {
        let mut r = two();
        run(&mut r, [0x9F, 60, 100]);
        nxt(&mut r);
        assert_eq!(run(&mut r, [0x80, 60, 0]), vec![(1, [0x80, 60, 0])]);
        assert_eq!(run(&mut r, [0x8F, 60, 0]), vec![(0, [0x8F, 60, 0])]);
    }

    #[test]
    fn poly_aftertouch_goes_to_the_note_holders() {
        let mut r = two();
        run(&mut r, ON60);
        nxt(&mut r);
        assert_eq!(run(&mut r, [0xA0, 60, 40]), vec![(0, [0xA0, 60, 40])]);
        assert_eq!(run(&mut r, [0xA0, 61, 40]), vec![]);
    }

    #[test]
    fn program_change_is_dropped() {
        let mut r = two();
        assert_eq!(run(&mut r, [0xC0, 5, 0]), vec![]);
    }

    #[test]
    fn expression_and_a_held_sustain_are_carried() {
        let mut r = two();
        run(&mut r, [0xB0, 11, 30]);
        run(&mut r, [0xB0, 64, 127]);
        assert_eq!(nxt(&mut r), (true, vec![(1, [0xB0, 11, 30]), (1, [0xB0, 64, 127])]));
    }

    #[test]
    fn a_continuous_pedal_held_across_a_change_reaches_both_steps() {
        // A half-damper pedal sends many values while held; the press and a change mark slots,
        // and the new step gets the pedal where it is.
        let mut r = two();
        assert_eq!(run(&mut r, [0xB0, 64, 100]), vec![(0, [0xB0, 64, 100])]);
        assert_eq!(nxt(&mut r), (true, vec![(1, [0xB0, 64, 100])]));
        assert_eq!(run(&mut r, [0xB0, 64, 90]), vec![(0, [0xB0, 64, 90]), (1, [0xB0, 64, 90])]);
        assert_eq!(run(&mut r, [0xB0, 64, 0]), vec![(0, [0xB0, 64, 0]), (1, [0xB0, 64, 0])]);
        assert_eq!(run(&mut r, [0xB0, 64, 80]), vec![(1, [0xB0, 64, 80])]);
    }

    #[test]
    fn a_half_pedal_value_left_on_the_old_step_follows_the_pedal_down_to_zero() {
        // Lifted through half (50) after the change, then all the way: the old step's sounds get
        // every value until 0, so none is left half-damped.
        let mut r = two();
        run(&mut r, [0xB0, 64, 100]);
        nxt(&mut r);
        assert_eq!(run(&mut r, [0xB0, 64, 50]), vec![(0, [0xB0, 64, 50]), (1, [0xB0, 64, 50])]);
        assert_eq!(run(&mut r, [0xB0, 64, 20]), vec![(0, [0xB0, 64, 20]), (1, [0xB0, 64, 20])]);
        assert_eq!(run(&mut r, [0xB0, 64, 0]), vec![(0, [0xB0, 64, 0]), (1, [0xB0, 64, 0])]);
        assert_eq!(run(&mut r, [0xB0, 64, 10]), vec![(1, [0xB0, 64, 10])], "at 0 the old step is let go");

        // Ridden below 64 only (never a press), then a change: the old step still gets the 0.
        let mut r = two();
        assert_eq!(run(&mut r, [0xB0, 64, 30]), vec![(0, [0xB0, 64, 30])]);
        nxt(&mut r);
        assert_eq!(run(&mut r, [0xB0, 64, 0]), vec![(0, [0xB0, 64, 0]), (1, [0xB0, 64, 0])]);
    }

    #[test]
    #[should_panic]
    fn slot_64_is_refused() {
        Router::new(&[vec![64]]);
    }

    #[test]
    #[should_panic]
    fn an_empty_step_is_refused() {
        Router::new(&[vec![0], vec![]]);
    }

    #[test]
    fn panic_releases_every_slot_and_forgets_held_notes() {
        let mut r = Router::new(&[vec![0], vec![1, 2]]);
        run(&mut r, [0x9F, 60, 100]);
        run(&mut r, [0xBF, 64, 127]);
        nxt(&mut r);
        run(&mut r, [0x9F, 64, 100]);
        let mut v = Vec::new();
        r.panic(&mut |s, m| v.push((s, m)));
        let msgs = [[0xBF, 64, 0], [0xBF, 123, 0], [0xBF, 120, 0]];
        let want: Sent = (0..3).flat_map(|s| msgs.iter().map(move |&m| (s, m))).collect();
        assert_eq!(v, want);
        assert_eq!(r.step(), 1, "the step is kept");
        assert_eq!(run(&mut r, [0x8F, 60, 0]), vec![(1, [0x8F, 60, 0]), (2, [0x8F, 60, 0])], "held notes forgotten");
        assert_eq!(run(&mut r, [0xBF, 64, 0]), vec![(1, [0xBF, 64, 0]), (2, [0xBF, 64, 0])], "pedal forgotten");
    }

    #[test]
    fn panic_silences_all_active_channels() {
        let mut r = Router::new(&[vec![0], vec![1]]);
        // Held note on ch 0, released note (tail) on ch 2, pedal down on ch 5.
        run(&mut r, [0x90, 60, 100]);
        run(&mut r, [0x92, 64, 100]);
        run(&mut r, [0x82, 64, 0]);
        run(&mut r, [0xB5, 64, 127]);
        let mut v = Vec::new();
        r.panic(&mut |s, m| v.push((s, m)));
        for s in 0..2 {
            for ch in [0u8, 2, 5, 15] {
                assert!(v.contains(&(s, [0xB0 | ch, 64, 0])), "slot {s} ch {ch} sustain off");
                assert!(v.contains(&(s, [0xB0 | ch, 123, 0])), "slot {s} ch {ch} all notes off");
                assert!(v.contains(&(s, [0xB0 | ch, 120, 0])), "slot {s} ch {ch} all sound off");
            }
        }
        // Subsequent panic after nothing played only emits default channel 16.
        let mut v2 = Vec::new();
        r.panic(&mut |s, m| v2.push((s, m)));
        let msgs = [[0xBF, 64, 0], [0xBF, 123, 0], [0xBF, 120, 0]];
        let want: Sent = (0..2).flat_map(|s| msgs.iter().map(move |&m| (s, m))).collect();
        assert_eq!(v2, want);
    }
}
