// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Live FX: the FX rack that ships with Live OS (2026-12-15). Ours from scratch
//! (GPL-3.0-or-later with the rest), so anyone running Live OS has the rack screens, a sound's
//! own effects and the shared sends without any other plugin.
//!
//! A VST2 effect like any other in `/storage/VST2 Plugins`, with the parameters Live OS's rack
//! screens drive (`rig::fxunits`): eight units in series, each a Type and six knobs, then one
//! Clock per unit (on: its time follows the host's tempo). The Type's value picks one of the 52
//! types in `types::TYPES`; a knob a type does not use is named "Unit N Knob K". No editor; the
//! state is the parameters.

pub mod dsp;
pub mod types;
pub mod units;

use live_plugin::{export, Block, Host, Info, Params, Plugin};
use types::{type_of, Algo, TYPES};
use units::{Ctx, Unit};

/// Units in the rack, and parameters per unit (Type and six knobs).
pub const UNITS: usize = 8;
pub const PER_UNIT: usize = 7;
/// The Clocks come after the units' parameters.
pub const CLOCKS: usize = UNITS * PER_UNIT;
pub const PARAMS: usize = CLOCKS + UNITS;
/// A knob's value where it starts: the middle, as Live OS sets a clean rack.
pub const MIDDLE: f32 = 64.0 / 127.0;

/// The name, display and value of parameter `i` with `params` as they are.
pub fn param_name(params: &[f32; PARAMS], i: usize) -> String {
    if i >= CLOCKS {
        return format!("Unit {} Clock", i - CLOCKS + 1);
    }
    let (u, slot) = (i / PER_UNIT, i % PER_UNIT);
    if slot == 0 {
        return format!("Unit {} Type", u + 1);
    }
    let t = &TYPES[type_of(params[u * PER_UNIT])];
    match t.knobs.get(slot - 1) {
        Some((name, _)) => format!("Unit {} {name}", u + 1),
        None => format!("Unit {} Knob {slot}", u + 1),
    }
}

/// What the screen shows for parameter `i`.
pub fn param_display(params: &[f32; PARAMS], i: usize) -> String {
    let Some(&v) = params.get(i) else { return String::new() };
    if i >= CLOCKS {
        return if v >= 0.5 { "On" } else { "Off" }.to_string();
    }
    let (u, slot) = (i / PER_UNIT, i % PER_UNIT);
    let t = &TYPES[type_of(params[u * PER_UNIT])];
    if slot == 0 {
        return t.name.to_string();
    }
    let clocked = params[CLOCKS + u] >= 0.5;
    match (t.algo, t.knobs.get(slot - 1)) {
        // A reverb's Decay reads in seconds, its type's own range.
        (Algo::Reverb(room), Some(_)) if slot == 1 => format!("{:.1} s", dsp::expo(v, room.decay.0, room.decay.1)),
        (_, Some((_, k))) => k.display(v, clocked),
        (_, None) => String::new(),
    }
}

/// The values a new rack starts with: every unit Off, its knobs in the middle, no Clocks.
pub fn defaults() -> [f32; PARAMS] {
    std::array::from_fn(|i| if i >= CLOCKS || i % PER_UNIT == 0 { 0.0 } else { MIDDLE })
}

/// The rack's sound: its units, in series.
pub struct Rack {
    pub rate: f32,
    units: Vec<Unit>,
}

impl Rack {
    pub fn new(rate: f32) -> Rack {
        Rack { rate, units: (0..UNITS).map(|_| Unit::new(rate)).collect() }
    }

    /// Runs `l`/`r` through every unit that is on, in place, at tempo `bpm`.
    pub fn process(&mut self, params: &[f32; PARAMS], bpm: f32, l: &mut [f32], r: &mut [f32]) {
        for (u, unit) in self.units.iter_mut().enumerate() {
            let base = u * PER_UNIT;
            unit.set_type(type_of(params[base]));
            if unit.ty() == 0 {
                continue;
            }
            let k: [f32; 6] = std::array::from_fn(|i| params[base + 1 + i]);
            let ctx = Ctx { rate: self.rate, bpm, clocked: params[CLOCKS + u] >= 0.5 };
            unit.process(&k, &ctx, l, r);
        }
        for x in l.iter_mut().chain(r.iter_mut()) {
            if !x.is_finite() {
                *x = 0.0;
            }
        }
    }
}

pub struct LiveFx {
    params: Params<PARAMS>,
}

impl Plugin for LiveFx {
    const INFO: Info = Info { name: "Live FX", id: *b"LvFx", params: PARAMS, name_len: MAX_TEXT, display_len: MAX_TEXT, ..Info::EFFECT };
    type Audio = Rack;

    fn new(_host: Host) -> (Self, Rack) {
        (LiveFx { params: Params::new(defaults()) }, Rack::new(48_000.0))
    }

    fn param(&self, i: usize) -> f32 {
        self.params.get(i)
    }

    fn set_param(&self, i: usize, v: f32) {
        self.params.set(i, v);
    }

    fn param_name(&self, i: usize) -> String {
        param_name(&self.params.all(), i)
    }

    fn param_display(&self, i: usize) -> String {
        param_display(&self.params.all(), i)
    }

    /// The rack is built again for the rate (its pools are sized by it).
    fn set_rate(&self, rack: &mut Rack, rate: f32) {
        if rack.rate != rate {
            *rack = Rack::new(rate);
        }
    }

    /// A reverb's tail, at most: the longest cathedral.
    fn tail(&self, rate: f32) -> usize {
        (rate * 12.0) as usize
    }

    fn process(&self, rack: &mut Rack, block: &Block, l: &mut [f32], r: &mut [f32]) {
        let bpm = block.host.tempo().unwrap_or(120.0);
        rack.process(&self.params.all(), bpm, l, r);
    }
}

/// The longest name and value text written.
const MAX_TEXT: usize = live_plugin::vst2::abi::MAX_PARAM_STR_LEN;

export!(LiveFx);

#[cfg(test)]
mod tests;
