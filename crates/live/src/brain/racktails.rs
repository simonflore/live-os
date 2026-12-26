// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Rack tails: notes held over a change keep the FX rack they were playing through.
//!
//! The racks are shared, and each step gives them its own units (`give_racks`). A sound the
//! set left while its keys or pedal held it, or while it still rang, kept sending into its rack,
//! which then played the new step's units: the held notes went on with other effects. Seen 16
//! Dec 2026 (owner: "the sound hangs on but changes, as if the plugin plays with other FX"); a
//! stage keyboard's imported program runs its reverb and rotary on a rack (`racks_only`), so
//! nearly every song change with a held chord did it.
//!
//! Ours (owner's pick, 16 Dec 2026, as a stage keyboard keeps the held notes' effects over a
//! program change): a rack whose units the next position changes gets a spare host with those
//! units ahead (`ready_racks`). At the change the spare becomes the rack, and the old host, its
//! units and reverb tail intact, rings out on a bus of its own with the sounds that left
//! (`swap_rack`). Once those have been quiet for `BUS_TAIL` it becomes the spare again
//! (`end_rack_tails`). Without a spare ready (a jump, no memory) the rack takes the new units in
//! place as before.

use super::*;

/// How long after a move a rack's spare may start: long enough for the move's own render to
/// settle, short enough that a second transition seconds later already has a spare ready.
const SPARE_AFTER_MOVE: Duration = Duration::from_millis(500);

/// Maximum concurrent tail hosts kept ringing for any single rack so rapid consecutive
/// transitions stay gapless without starving slots.
const MAX_RACK_TAILS_PER_RACK: usize = 3;

/// A rack's spare starts only while more slots than this are free.
const SPARE_KEEPS_FREE: usize = 4;

/// How long after `end_rack_tail` mutes a recycled tail before `ready_racks` may call `SetState`
/// on it (twice the engine's 50 ms gain ramp so no block is missed while ramping to silence).
const SPARE_SETTLE: Duration = Duration::from_millis(100);

/// A sound leaving the step at a change, as it sent into the racks before it.
#[derive(Debug, Clone)]
pub(super) struct Leaving {
    /// The sound's slot.
    pub slot: usize,
    /// The slot whose sends carry its rack sends: its last stage (own chain, FX plugins) or it.
    pub last: usize,
    /// Those sends as they were.
    pub sends: [f32; SENDS],
}

/// An old rack host ringing out with the sounds that left on its own bus.
#[derive(Debug, Clone)]
pub(super) struct RackTail {
    pub rack: usize,
    pub slot: usize,
    pub bus: usize,
    /// Its units (what it was given).
    pub given: PluginState,
    /// The sounds that send into it: their slot, last stage and send amount.
    pub feeders: Vec<(usize, usize, f32)>,
    /// Since when none of them has been held or heard.
    pub quiet_from: Option<Instant>,
    /// True once silenced by PANIC (`quiet_rack_tails`), so `end_rack_tails` does not wait for
    /// the host's pre-gain reverb tail to decay before recycling it.
    pub panicked: bool,
}

/// The step's reverb and delay before a change, ringing out in the render loop's tail units
/// with the sounds that left (`ToRender::FxTail`).
#[derive(Debug, Clone)]
pub(super) struct FxTail {
    /// The buses those sounds send to the tail reverb and delay on.
    pub reverb_bus: Option<usize>,
    pub delay_bus: Option<usize>,
    /// The sounds: their slot, last stage, and reverb and delay send amounts.
    pub feeders: Vec<(usize, usize, f32, f32)>,
    pub quiet_from: Option<Instant>,
}

/// The FX units as `ToRender::Fx` gives them: reverb gain, decay, delay gain, time, feedback.
pub(super) type FxSent = [f32; 5];

impl Brain {
    /// A sound that left still sends into tails (`left_sends`): those on `buses` end, the rest
    /// stay (racks that did not change, other tails).
    fn unsend_left(&mut self, s: usize, buses: &[usize], o: &mut dyn Out) {
        let playing = self.playing_mask();
        let Some((last, sends)) = self.left_sends.get_mut(&s) else { return };
        let last = *last;
        for &b in buses {
            sends[b] = 0.0;
        }
        let sends = *sends;
        if sends.iter().all(|&g| g == 0.0) {
            self.left_sends.remove(&s);
        }
        if playing & (1 << s | 1 << last) == 0 && self.used[s] && self.used[last] {
            o.render(ToRender::Sends { slot: last as u8, sends });
        }
    }

    /// A sound that left is sent on as `sends` (from its last stage `last`).
    fn send_left(&mut self, s: usize, last: usize, sends: [f32; SENDS], o: &mut dyn Out) {
        self.left_sends.insert(s, (last, sends));
        o.render(ToRender::Sends { slot: last as u8, sends });
    }

    /// At a move (`apply`, before `render_fx`): when the step's reverb or delay change and were
    /// heard, the units playing ring out as they are and spare ones take the new step; the sounds
    /// that left still ringing send to the ringing ones (their own buses).
    pub(super) fn swap_fx(&mut self, o: &mut dyn Out) {
        if self.leaving.is_empty() {
            return;
        }
        let Some(old) = self.fx_sent.get() else { return };
        if old == self.fx_values() || (old[0] <= 0.0 && old[2] <= 0.0) {
            return;
        }
        let now = Instant::now();
        let here = self.current_mask_of_step();
        let ringing = |b: &Brain, s: usize| here & 1 << s == 0 && (b.keys_held & 1 << s != 0 || b.sounding(s, now));
        // Sounds an older tail still holds go on into this one (its units are the spare ones
        // the new step takes): their sends there move back to the reverb and delay. Track which
        // buses each handed feeder was actually sending on so MoveSend transfers cleanly.
        let mut handed: Vec<(Leaving, Option<usize>, Option<usize>)> = Vec::new();
        let mut old_src: HashMap<usize, (Option<usize>, Option<usize>)> = HashMap::new();
        if let Some(t) = self.fx_tail.take() {
            o.render(ToRender::FxTail { swap: false, reverb_bus: None, delay_bus: None });
            let buses: Vec<usize> = [t.reverb_bus, t.delay_bus].into_iter().flatten().collect();
            for &(s, last, rg, dg) in &t.feeders {
                let still = ringing(self, s) && self.used[s] && self.used[last];
                if !still {
                    self.unsend_left(s, &buses, o);
                    continue;
                }
                if let Some(at) = self.leaving.iter_mut().find(|l| l.slot == s) {
                    for &b in &buses {
                        at.sends[b] = 0.0;
                    }
                    if rg > 0.0 {
                        at.sends[0] = rg;
                    }
                    if dg > 0.0 {
                        at.sends[1] = dg;
                    }
                    old_src.insert(s, (t.reverb_bus.filter(|_| rg > 0.0), t.delay_bus.filter(|_| dg > 0.0)));
                } else if let Some((_, mut sends)) = self.left_sends.get(&s).copied() {
                    for &b in &buses {
                        sends[b] = 0.0;
                    }
                    (sends[0], sends[1]) = (rg, dg);
                    handed.push((Leaving { slot: s, last, sends }, t.reverb_bus.filter(|_| rg > 0.0), t.delay_bus.filter(|_| dg > 0.0)));
                } else {
                    self.unsend_left(s, &buses, o);
                }
            }
        }
        let mut feeders: Vec<Leaving> = self.leaving.iter().filter(|l| (l.sends[0] > 0.0 || l.sends[1] > 0.0) && ringing(self, l.slot)).cloned().collect();
        for (l, ob, db) in handed {
            old_src.insert(l.slot, (ob, db));
            feeders.push(l);
        }
        let mut taken = self.chain_buses_taken();
        let mut pick = |unit: usize, gain: f32| -> Option<usize> {
            if gain <= 0.0 || !feeders.iter().any(|f| f.sends[unit] > 0.0) {
                return None;
            }
            let b = CHAIN_BUSES.clone().find(|b| !taken.contains(b))?;
            taken.push(b);
            Some(b)
        };
        let (reverb_bus, delay_bus) = (pick(0, old[0]), pick(1, old[2]));
        o.render(ToRender::FxTail { swap: true, reverb_bus: reverb_bus.map(|b| b as u8), delay_bus: delay_bus.map(|b| b as u8) });
        let mut kept = Vec::new();
        for f in &feeders {
            let mut sends = f.sends;
            let (rg, dg) = (sends[0], sends[1]);
            let (src_r, src_d) = old_src.get(&f.slot).copied().unwrap_or((None, None));
            // Without a bus of its own a send goes on into the new step's unit.
            if let Some(b) = reverb_bus {
                if rg > 0.0 {
                    o.render(ToRender::MoveSend { slot: f.last as u8, from: src_r.unwrap_or(0) as u8, to: b as u8 });
                }
                (sends[b], sends[0]) = (rg, 0.0);
            } else if let Some(from) = src_r {
                o.render(ToRender::MoveSend { slot: f.last as u8, from: from as u8, to: 0 });
            }
            if let Some(b) = delay_bus {
                if dg > 0.0 {
                    o.render(ToRender::MoveSend { slot: f.last as u8, from: src_d.unwrap_or(1) as u8, to: b as u8 });
                }
                (sends[b], sends[1]) = (dg, 0.0);
            } else if let Some(from) = src_d {
                o.render(ToRender::MoveSend { slot: f.last as u8, from: from as u8, to: 1 });
            }
            if let Some(at) = self.leaving.iter_mut().find(|l| l.slot == f.slot) {
                at.sends = sends;
            }
            self.send_left(f.slot, f.last, sends, o);
            kept.push((f.slot, f.last, if reverb_bus.is_some() { rg } else { 0.0 }, if delay_bus.is_some() { dg } else { 0.0 }));
        }
        self.fx_tail = Some(FxTail { reverb_bus, delay_bus, feeders: kept, quiet_from: None });
    }

    /// The FX tail ends now: the tail units go off and the sounds that fed them send there no more.
    pub(super) fn end_fx_tail(&mut self, o: &mut dyn Out) {
        let Some(t) = self.fx_tail.take() else { return };
        o.render(ToRender::FxTail { swap: false, reverb_bus: None, delay_bus: None });
        let buses: Vec<usize> = [t.reverb_bus, t.delay_bus].into_iter().flatten().collect();
        for &(s, _, _, _) in &t.feeders {
            self.unsend_left(s, &buses, o);
        }
    }

    /// The FX tail ends once its sounds have been quiet for `BUS_TAIL`. Called often.
    fn end_fx_tail_when_quiet(&mut self, o: &mut dyn Out, now: Instant) {
        let playing = self.current_mask;
        let (held, used) = (self.keys_held, self.used.clone());
        let heard = |s: usize| self.sounded.get(s).copied().flatten().is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(500));
        let ringing = {
            let Some(t) = self.fx_tail.as_ref() else { return };
            t.feeders.iter().any(|&(s, last, _, _)| playing & 1 << s == 0 && used[s] && used[last] && (held & 1 << s != 0 || heard(s)))
        };
        let Some(t) = self.fx_tail.as_mut() else { return };
        t.feeders.retain(|&(s, last, _, _)| playing & 1 << s == 0 && used[s] && used[last]);
        if ringing {
            t.quiet_from = None;
            return;
        }
        let since = *t.quiet_from.get_or_insert(now);
        if now.saturating_duration_since(since) >= BUS_TAIL {
            self.end_fx_tail(o);
        }
    }

    /// The values `render_fx` sends for the step now.
    pub(super) fn fx_values(&self) -> FxSent {
        let sf = self.step_fx();
        let f = &sf.units;
        let tempo = self.followed_bpm().or_else(|| self.tapped_bpm()).or(self.song().and_then(|s| s.tempo));
        [if sf.reverb { db_to_gain(f.reverb_db) } else { 0.0 }, f.reverb_decay, if sf.delay { db_to_gain(f.delay_db) } else { 0.0 }, f.delay_note.ms(tempo), f.delay_feedback]
    }

    /// A rack's units as given for `fx` (`give_racks`): empty ones clean, clocks set.
    pub(super) fn rack_want(fx: &sounds::StepFx, r: usize) -> PluginState {
        let mut want = fx.racks.get(r).filter(|st| !st.params.is_empty() || st.chunk.is_some()).cloned().unwrap_or_else(fxunits::clean_state);
        fxunits::with_clocks(&mut want);
        want
    }

    /// Slot `s` runs a rack's spare or a rack ringing out.
    pub(super) fn is_rack_extra(&self, s: usize) -> bool {
        self.rack_spare.iter().flatten().any(|(x, _)| *x == s) || self.rack_tails.iter().any(|t| t.slot == s)
    }

    /// The step's FX at the position Next goes to: the song's next step, or the next song's
    /// first one when the change between them is gapless. None: not loaded, or not gapless.
    fn next_step_fx(&self) -> Option<sounds::StepFx> {
        let song = self.song()?;
        let seq = Self::sequence(song);
        let (g, at) = if self.pos.step + 1 < seq.len() { (song, self.pos.step + 1) } else { (self.set.song(self.pos.song + 1)?, 0) };
        let l = self.loaded.get(&g.song_id)?;
        // Only what is loaded is read: this runs on every pass of the brain's loop.
        if at == 0 && !(l.sounds.gapless && self.loaded.get(&song.song_id).is_some_and(|x| x.sounds.gapless)) {
            return None;
        }
        let seq = Self::sequence(g);
        let src = l.sounds.source_step(&seq, at)?;
        Some(l.sounds.steps.get(src)?.fx.clone())
    }

    /// Each rack whose units the next position changes gets a spare host holding them, when
    /// there is the memory for one without letting a song go. Called with `ready_ahead`.
    pub(super) fn ready_racks(&mut self, h: &mut dyn Hosts, now: Instant) {
        let Some(rack) = self.devtab.rack_name().map(str::to_string) else { return };
        let Some(fx) = self.next_step_fx() else { return };
        self.rack_spare.resize(self.rack_slot.len(), None);
        for r in 0..self.rack_slot.len() {
            let want = Self::rack_want(&fx, r);
            if self.rack_given.get(r) == Some(&want) {
                continue;
            }
            match self.rack_spare[r].clone() {
                Some((s, given)) => {
                    let settling = self.rack_spare_ready_at.get(&s).is_some_and(|&at| now < at);
                    if given != want && !settling && !self.sounding(s, now) && h.status(s) == SlotStatus::Ok {
                        self.rack_spare_ready_at.remove(&s);
                        h.remember(s, &want);
                        if h.call(s, Req::SetState { state: want.clone() }) == Some(Resp::Ok) {
                            self.rack_spare[r] = Some((s, want));
                        }
                    }
                }
                None => {
                    // Allow a fresh spare even while an earlier tail of this rack is still ringing
                    // out (up to MAX_RACK_TAILS_PER_RACK), so a 2nd transition within BUS_TAIL (12 s)
                    // swaps cleanly instead of calling SetState on the live sounding rack.
                    let active_tails = self.rack_tails.iter().filter(|t| t.rack == r).count();
                    if active_tails >= MAX_RACK_TAILS_PER_RACK || self.moved_at.is_some_and(|t| now.saturating_duration_since(t) < SPARE_AFTER_MOVE) {
                        continue;
                    }
                    let room = self.avail_mb(h).is_none_or(|mb| mb >= self.need_mb(&rack, h) + GAPLESS_MARGIN_MB);
                    // Some slots stay free for sounds (`slot_for_sound` takes a spare back too).
                    let free = (0..NO_SLOT).filter(|&s| !self.used[s]).count();
                    let Some(s) = self.free_slot().filter(|_| room && free > SPARE_KEEPS_FREE) else { continue };
                    self.used[s] = true;
                    self.assign(h, s, &rack, &want);
                    h.remember(s, &want);
                    self.rack_spare[r] = Some((s, want));
                }
            }
        }
    }

    /// The sounds of the step playing now, plus any still-held/sounding slots from earlier steps
    /// that still send into shared racks or FX, noted before a move (`go`) so a rack or FX unit
    /// that changes on transition #2 or #3 keeps them ringing on the old unit too.
    pub(super) fn note_leaving(&mut self) {
        self.leaving.clear();
        self.leaving_db = (0..self.rack_slot.len()).map(|r| self.bus_return_db(r)).collect();
        let ii = self.on_ii();
        let mut out = Vec::new();
        if let Some((ls, slots)) = self.cur_layers() {
            for (layer, &s) in ls.iter().zip(slots).filter(|(l, &s)| s != NO_SLOT && !l.is_midi_out()) {
                let layer = layer.on_scene(ii);
                let mut stages: Vec<usize> = Vec::new();
                if layer.insert.is_some() {
                    stages.extend(self.inserts.get(&s).map(|&(r, _)| r));
                }
                stages.extend(self.fx_chain(s, &layer).iter().map(|&(x, _)| x));
                let (last, sends) = match stages.last() {
                    Some(&last) => (last, Self::sends_of(&Layer { mute: false, level_db: 0.0, ..layer.clone() })),
                    None => (s, Self::sends_of(&layer)),
                };
                if sends.iter().any(|&g| g > 0.0) {
                    out.push(Leaving { slot: s, last, sends });
                }
            }
        }
        let now = Instant::now();
        for (&s, &(last, sends)) in &self.left_sends {
            if !out.iter().any(|l| l.slot == s)
                && self.used.get(s).copied().unwrap_or(false)
                && self.used.get(last).copied().unwrap_or(false)
                && sends.iter().any(|&g| g > 0.0)
                && (self.keys_held & 1 << s != 0 || self.sounding(s, now))
            {
                out.push(Leaving { slot: s, last, sends });
            }
        }
        self.leaving = out;
    }

    /// Keeps track of sounds that left the step while still held/sounding even when no rack or FX
    /// changed on this move, so a subsequent move where a rack does change still moves them onto
    /// the tail bus.
    pub(super) fn remember_leaving(&mut self) {
        let now = Instant::now();
        for l in &self.leaving {
            if self.current_mask & 1 << l.slot == 0
                && self.used.get(l.slot).copied().unwrap_or(false)
                && self.used.get(l.last).copied().unwrap_or(false)
                && l.sends.iter().any(|&g| g > 0.0)
                && (self.keys_held & 1 << l.slot != 0 || self.sounding(l.slot, now))
            {
                self.left_sends.entry(l.slot).or_insert((l.last, l.sends));
            }
        }
    }

    /// Rack `r` is to take `want` at a move: when sounds that left still ring into it and its
    /// spare holds `want`, the spare takes the rack's place and the old host rings out with
    /// them on a bus of its own. True when it did (the rack has `want` then).
    pub(super) fn swap_rack(&mut self, r: usize, want: &PluginState, h: &mut dyn Hosts, o: &mut dyn Out) -> bool {
        let Some((spare, given)) = self.rack_spare.get(r).cloned().flatten() else { return false };
        if given != *want || h.status(spare) != SlotStatus::Ok {
            return false;
        }
        let now = Instant::now();
        let here = self.current_mask_of_step();
        let send = FX_UNITS + r;
        let feeders: Vec<Leaving> = self
            .leaving
            .iter()
            .filter(|l| here & 1 << l.slot == 0 && l.sends[send] > 0.0 && (self.keys_held & 1 << l.slot != 0 || self.sounding(l.slot, now)))
            .cloned()
            .collect();
        if feeders.is_empty() {
            return false;
        }
        let taken = self.chain_buses_taken();
        let Some(bus) = CHAIN_BUSES.clone().find(|b| !taken.contains(b)) else { return false };
        let old = self.rack_slot[r];
        let old_given = self.rack_given[r].clone();
        // The spare plays the send from now; the old host takes only its own bus.
        self.rack_slot[r] = spare;
        self.rack_given[r] = want.clone();
        self.rack_spare[r] = None;
        self.rack_spare_ready_at.remove(&spare);
        self.set_input(spare, Some(send as u8), o);
        self.set_input(old, Some(bus as u8), o);
        // Straight back into the mix at the return it had: the send's FX plugins after it are the new step's, and
        // those it played into ring out on a clock of their own (`bus_tails`).
        o.render(ToRender::Gain { slot: old as u8, gain: db_to_gain(self.leaving_db.get(r).copied().unwrap_or(0.0)) });
        o.render(ToRender::Sends { slot: old as u8, sends: [0.0; SENDS] });
        for f in &feeders {
            let at = self.leaving.iter_mut().find(|l| l.slot == f.slot).expect("noted");
            at.sends[bus] = at.sends[send];
            at.sends[send] = 0.0;
            let (s, last, sends) = (at.slot, at.last, at.sends);
            o.render(ToRender::MoveSend { slot: last as u8, from: send as u8, to: bus as u8 });
            self.send_left(s, last, sends, o);
        }
        self.rack_tails.push(RackTail { rack: r, slot: old, bus, given: old_given, feeders: feeders.iter().map(|f| (f.slot, f.last, f.sends[send])).collect(), quiet_from: None, panicked: false });
        if self.editing_rack == Some(r) {
            self.sections_for = None;
        }
        true
    }

    /// The new step's slots (set before `apply` takes them as `current_mask`).
    fn current_mask_of_step(&self) -> u64 {
        self.cur_layers().map_or(0, |(_, slots)| slots.iter().filter(|&&s| s < 64).fold(0, |m, &s| m | 1 << s))
    }

    /// Rack tails whose sounds have been quiet for `BUS_TAIL` end: the host becomes its rack's
    /// spare (cleared), or stops when the rack has one. Called often.
    pub(super) fn end_rack_tails(&mut self, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        // A sound back on the step is routed by it, one let go has no sends to keep.
        let (playing, used) = (self.current_mask, &self.used);
        self.left_sends.retain(|&s, (last, _)| playing & 1 << s == 0 && used[s] && used[*last]);
        self.end_fx_tail_when_quiet(o, now);
        if self.rack_tails.is_empty() {
            return;
        }
        let playing = self.current_mask;
        let used = self.used.clone();
        let mut done = Vec::new();
        for (i, t) in self.rack_tails.iter_mut().enumerate() {
            // A sound back on the step is routed by it; one let go is no feeder any more.
            t.feeders.retain(|&(s, last, _)| playing & 1 << s == 0 && used[s] && used[last]);
            let ringing = t.feeders.iter().any(|&(s, _, _)| playing & 1 << s == 0 && self.keys_held & 1 << s != 0);
            let heard = t.feeders.iter().any(|&(s, _, _)| playing & 1 << s == 0 && self.sounded.get(s).copied().flatten().is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(500)));
            if ringing || heard {
                t.quiet_from = None;
                continue;
            }
            let since = *t.quiet_from.get_or_insert(now);
            let elapsed = now.saturating_duration_since(since);
            if elapsed < BUS_TAIL {
                continue;
            }
            // Wait for the rack tail's own reverb/delay output to fall silent too (capped at
            // 2 * BUS_TAIL so a self-oscillating effect cannot hold a slot forever).
            let tail_heard = self.sounded.get(t.slot).copied().flatten().is_some_and(|at| now.saturating_duration_since(at) < Duration::from_millis(500));
            if !t.panicked && tail_heard && elapsed < BUS_TAIL * 2 {
                continue;
            }
            done.push(i);
        }
        for i in done.into_iter().rev() {
            let t = self.rack_tails.remove(i);
            self.end_rack_tail(t, h, o, now);
        }
    }

    /// Ends one rack tail now.
    fn end_rack_tail(&mut self, t: RackTail, h: &mut dyn Hosts, o: &mut dyn Out, now: Instant) {
        // The sounds that fed it send there no more (the bus may serve a chain next); what
        // other tails still take of them stays.
        for &(s, _, _) in &t.feeders {
            self.unsend_left(s, &[t.bus], o);
        }
        o.render(ToRender::Silence { slot: t.slot as u8 });
        o.render(ToRender::Gain { slot: t.slot as u8, gain: 0.0 });
        o.render(ToRender::Sends { slot: t.slot as u8, sends: [0.0; SENDS] });
        self.set_input(t.slot, None, o);
        self.rack_spare.resize(self.rack_slot.len(), None);
        if t.rack < self.rack_spare.len() && self.rack_spare[t.rack].is_none() {
            self.rack_spare[t.rack] = Some((t.slot, t.given));
            self.rack_spare_ready_at.insert(t.slot, now + SPARE_SETTLE);
        } else {
            self.rack_spare_ready_at.remove(&t.slot);
            self.stop_fx_host(t.slot, h, None);
        }
    }

    /// PANIC: the rack tails go silent at once and end at the next pass.
    /// The FX tail ends at once.
    pub(super) fn quiet_rack_tails(&mut self, o: &mut dyn Out) {
        for t in &mut self.rack_tails {
            o.render(ToRender::Gain { slot: t.slot as u8, gain: 0.0 });
            o.render(ToRender::Silence { slot: t.slot as u8 });
        }
        let tails = std::mem::take(&mut self.rack_tails);
        let feeders: Vec<(usize, usize)> = tails.iter().flat_map(|t| t.feeders.iter().map(|&(s, _, _)| (s, t.bus))).collect();
        // Their hosts stay as spares where there is room for one, silent until they swap in.
        for mut t in tails {
            t.feeders.clear();
            self.rack_tails.push(t);
        }
        self.end_fx_tail(o);
        for (s, bus) in feeders {
            self.unsend_left(s, &[bus], o);
        }
        let long_ago = Instant::now().checked_sub(BUS_TAIL * 2);
        for t in &mut self.rack_tails {
            t.quiet_from = long_ago.or(t.quiet_from);
            t.panicked = true;
        }
    }

    /// Memory is short: the spares go first (`free_memory`). Tails stay: a held chord is worth
    /// more, and they end with it.
    pub(super) fn drop_rack_spares(&mut self, h: &mut dyn Hosts) {
        let slots: Vec<usize> = self.rack_spare.iter_mut().filter_map(Option::take).map(|(s, _)| s).collect();
        for s in slots {
            self.rack_spare_ready_at.remove(&s);
            self.stop_fx_host(s, h, None);
        }
    }
}
