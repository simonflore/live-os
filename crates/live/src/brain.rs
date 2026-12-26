// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The live engine's non-real-time half: where in the set we are, which sounds play, the edits.
//!
//! It owns the set, the position and the songs' sounds, gives every layer of the songs held
//! ready a plugin slot, and tells the render thread which slots the keys reach (`ToRender`). It
//! never runs on the audio thread: a host's control line, a file write or a plugin load may take
//! milliseconds here and nothing is late because of it.
//!
//! Ours (spec "On stage"): the song before, the current song and the next one are loaded, so Next is gapless
//! inside a song and into the next song, tails ring out, and going back is instant. Edits are live; they are written two seconds after the
//! last one, and before a song's sounds are let go.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use engine::controls::Button;
use engine::leds::Led;
use hostlink::ctl::{Req, Resp};
use rig::proto::{Cmd, KnobView, LayerView, PanelParam, PanelView, View};
use rig::skin::{self, Skin};
use std::sync::Arc;
use rig::sounds::{PerformKnob, PERFORM_KNOBS};
use crate::zone::Zone;
use rig::params::{self as rparams, Section};
use rig::fxunits;
use rig::pedals::Action;

mod remote;
mod pads;
mod board;
mod devpanel;
mod midi;
mod accel;
mod audio_in;
mod tempo;
mod command;
mod devices;
mod fx;
mod fxplugins;
mod buses;
mod health;
mod knobs;
mod layers;
mod lights;
mod memory;
mod morphs;
mod panel;
mod pedals;
mod perform;
mod saving;
mod scenes;
mod sharing;
mod surface;
mod view;
mod arp;
mod play;
mod trying;
mod scratch;
mod rest;
mod parts;
mod stats;
mod harmony;
mod follow;
mod gapless;
mod racktails;
mod levels;
pub use stats::{RawSlot, RawStats};
pub use follow::FollowInput;
pub use remote::Remote;

/// The quick page's section name.
const QUICK: &str = "Quick";
use rig::devices::DeviceTable;
use rig::sounds::{self, Layer, SaveMode, SongSounds, StepSounds, WHOLE_SONG};
use setlist::{Position, Set, Song};
use vst2::PluginState;

/// Plugin slots the engine attaches at start.
pub const SLOTS: usize = 32;
/// The slot of a sound that could not start (no free slot, not enough memory). It never runs, so
/// such a sound is silent, but every sound keeps its place: the layers and their slots are paired
/// by position everywhere, and a sound left out would hand the next one's slot to it.
pub const NO_SLOT: usize = SLOTS - 1;

/// Solo keys past every slot: a MIDI out layer's is this plus its place in the step's layers.
const OUT_SOLO: usize = 1 << 20;

/// What layer `l`, at place `i` on slot `s`, is soloed by (`Brain::solo`).
fn solo_key(i: usize, l: &Layer, s: usize) -> usize {
    if l.is_midi_out() { OUT_SOLO + i } else { s }
}
/// The built-in FX units, on buses 0 and 1; rack r takes bus `FX_UNITS + r`.
pub const FX_UNITS: usize = 2;
/// The sends a slot has: the built-in units', then one per rack.
pub const SENDS: usize = 32;
/// The buses the sounds' own chains (inserts) and FX plugins take, after the racks'.
const CHAIN_BUSES: std::ops::Range<usize> = FX_UNITS + sounds::MAX_RACKS..SENDS;
/// Help open on the screen holds the MPC's buttons this long after the last thing done in it.
const HELP_IDLE: Duration = Duration::from_secs(300);
/// Edits are written this long after the last one.
const AUTOSAVE_AFTER: Duration = Duration::from_secs(2);
/// After an autosave that could not write, the next try waits this much longer, doubling up to
/// `SAVE_WAIT_MAX` while writes keep failing.
const SAVE_WAIT_FIRST: Duration = Duration::from_secs(2);
const SAVE_WAIT_MAX: Duration = Duration::from_secs(60);
/// What a save asked for while Locked answers.
pub(crate) const LOCKED: &str = "Locked: nothing is saved (Settings › Saving)";
/// A Q-Link tick at a normal speed moves a parameter this much (0..1); slower less, faster more,
/// SHIFT least (`accel`).
const KNOB_STEP: f32 = 0.005;
/// The name a Perform Q-Link shows when it turns morphs (`MorphSource::Knob`) instead of a
/// pinned parameter.
const MORPH_KNOB: &str = "Morph";

/// `ToRender::UsbStrips`: the pair carries the reverb's return, the delay's, the line in (as heard
/// in the mix), or nothing.
pub const USB_REVERB: u8 = 254;
pub const USB_DELAY: u8 = 253;
pub const USB_NONE: u8 = 255;
pub const USB_LINE: u8 = 252;

/// What else a kit depends on: the song's bar (its bits) and the ports of the MIDI pads' devices.
pub(crate) type PadTimeKey = (u64, Vec<(String, Option<u8>)>);

/// Converts `sounds::MonoMode` into `engine::eq::Mono`'s wire code.
pub(super) fn mono_code(m: sounds::MonoMode) -> u8 {
    match m {
        sounds::MonoMode::Off => engine::eq::Mono::OFF,
        sounds::MonoMode::Sum => engine::eq::Mono::SUM,
        sounds::MonoMode::Left => engine::eq::Mono::LEFT,
    }
}

/// What the render thread is told.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum ToRender {
    /// The slots the keys reach now (a step change).
    Current(u64),
    /// What each stereo pair after the main mix carries over USB (`engine::usbout`), in the
    /// mixer's order: a slot, or `USB_LINE`, `USB_REVERB`, `USB_DELAY`, `USB_NONE`.
    UsbStrips([u8; engine::usbout::PAIRS]),
    /// A slot's zone: keys, velocities, transpose and curve.
    Zone { slot: u8, zone: crate::zone::Zone },
    Gain { slot: u8, gain: f32 },
    /// Note-offs and sound-off to one slot (its zone changed under held keys, or it was let go).
    Silence { slot: u8 },
    LineGain(f32),
    /// The line in goes straight to the mix (false: only to the sounds that take it, a vocoder's
    /// voice, on a step that has one).
    LineDirect(bool),
    /// The master limiter on or off.
    Limiter(bool),
    /// The output boost before the master EQ and limiter, dB.
    Boost(f32),
    /// The song's level, dB (Level match): its sounds and FX, after the measuring point.
    SongLevel(f32),
    /// The master EQ, dB: low, mid, high.
    Eq([f32; 3]),
    /// Master high-pass filter before EQ and limiter, Hz (0 = off).
    Hpf(f32),
    /// Master mono mode (`engine::eq::Mono`: 0 off, 1 sum, 2 left).
    Mono(u8),
    /// The FX units: returns as gains, the reverb's decay, the delay's time and feedback.
    Fx { reverb_gain: f32, reverb_decay: f32, delay_gain: f32, delay_ms: f32, delay_feedback: f32 },
    /// The step's reverb and delay before a change ring out (`racktails::FxTail`). `swap`: the
    /// units playing become the tail ones with their returns, spare ones take the step (the
    /// `Fx` that follows). The buses the held sounds send to the tail units on; both None
    /// without `swap`: the tail is done, off.
    FxTail { swap: bool, reverb_bus: Option<u8>, delay_bus: Option<u8> },
    /// A slot's sends to the buses, gains: reverb, delay, then the racks.
    Sends { slot: u8, sends: [f32; SENDS] },
    /// Atomically transfers a slot's send (value and target) from bus `from` to bus `to`, with no
    /// 50 ms ramp dip or cross-bus splash (`Engine::move_slot_send`).
    MoveSend { slot: u8, from: u8, to: u8 },
    /// A gain on a slot's sound before its level and sends: the expression pedal.
    Trim { slot: u8, gain: f32 },
    /// A slot is an FX rack that takes this bus as its audio in (None: an instrument).
    Input { slot: u8, bus: Option<u8> },
    /// All notes and sound off everywhere, MIDI OUT too.
    Panic,
    /// Stop lived with this exit code (`power::EXIT_POWER_OFF`): the brain has saved what it
    /// should, the render loop fades out and stops as on a SIGTERM.
    Exit(u8),
    /// A keybed message to the current sounds only (not MIDI OUT).
    Keys([u8; 3]),
    /// MIDI clock to MIDI OUT at this tempo; `start`: a song became current (Start, from beat one).
    Clock { bpm: f64, start: bool },
    /// MIDI clock to MIDI OUT stopped (Stop).
    ClockStop,
    /// A slot's arpeggiator (`live::arp`): None plays straight.
    Arp { slot: u8, arp: Option<rig::arp::ArpSettings> },
    /// The song transport (`live::transport`): its tempo, meter and swing, and whether arps lock
    /// to its grid (a Grid song); `start`: bar 1 is now.
    Transport { bpm: f64, beats: u8, unit: u8, swing: f32, grid: bool, start: bool },
    /// The song transport stopped (no song).
    TransportStop,
    /// Moves the song transport this many beats (tempo following keeps it on the drummer's beat).
    TransportNudge { beats: f64 },
    /// The keybed moved this many octaves (before any zone, MIDI OUT too).
    KeybedOctave(i8),
    /// The keybed stands in for the aux keyboard: its messages come from this input on this
    /// channel 1-16 (`crate::zone::keybed_from`); None: it is the MPC's keys.
    KeybedAs(Option<(u8, u8)>),
    /// A new sample kit (`crate::pads::kit_to_addr`); the one it replaces comes back as
    /// `FromRender::Retire`.
    Kit(usize),
    /// What the pads do (`crate::pads::PadRole` as its code).
    Pads(u8),
    /// Play a kit pad (0..=64, 64 the preview) from the screen; velocity 0 stops it.
    PadHit { pad: u8, velocity: u8 },
    /// What the pads play while they play notes (`crate::pads::PadLayout`).
    PadLayout(crate::pads::PadLayout),
    /// MIDI out layer slot `k` (slot `SLOTS + k` for the routers and zones) plays this device
    /// and channel (`crate::midiout`).
    Out { k: u8, target: Option<crate::midiout::OutTarget> },
    /// What a device's MIDI is for (`rig::midi::Role`): its notes play the keys' sounds, it is a
    /// pedal box (pedal actions only, no notes), its controllers go up for morphs and learning,
    /// it gets the clock.
    /// `shape` is how its notes and sustain come in, and whether its clock has start/stop;
    /// `mapped`: it has learned controls (or is learning one), so its notes and controllers go
    /// up too (`FromRender::PortCc`).
    PortRoles { port: u8, keys: bool, pedals: bool, controller: bool, clock: bool, shape: rig::midi::Shape, mapped: bool },
    /// The song's sequencer parts (`crate::parts::to_addr`, 0: none) and its transpose; the
    /// parts they replace come back as `FromRender::RetireParts`.
    Parts { addr: usize, transpose: i8 },
    /// Each part's slot in this step (`crate::parts::NO_SLOT`: its layer isn't in the step).
    PartSlots([u8; rig::parts::MAX_PARTS]),
    /// A step's cues for the parts (`rig::parts::Cue::code`), each at its part's boundary.
    PartsCue([i16; rig::parts::MAX_PARTS]),
    /// The parts start with these clips (`Cue::code`) from bar 1, after `count_in` bars: the
    /// transport starts over too, and the MIDI clock gives Start on the downbeat.
    PartsPlay { clips: [i16; rig::parts::MAX_PARTS], count_in: u8 },
    /// The parts stop at the next bar, or `now`.
    PartsStop { now: bool },
    /// A part muted or unmuted at its boundary.
    PartMute { part: u8, mute: bool },
    /// FILL held (pad 13) or let go: from the next beat.
    PartsFill(bool),
    /// Vamp held (NEXT SEQ) or let go: the bar just played repeats from the next bar line.
    PartsVamp(bool),
}

/// What the render thread hands up from the surface.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum FromRender {
    /// A Next press that passed the lockout.
    Next,
    /// Back one step (a held footswitch).
    Prev,
    Button { button: Button, down: bool },
    Knob { knob: u8, delta: i8 },
    KnobTouch { knob: u8, down: bool },
    Wheel(i8),
    Pad { pad: u8, velocity: u8 },
    /// A key pressed on the keybed (note number, before any zone), for zone learning.
    Key(u8),
    /// A message from MIDI IN (not a footswitch given on the command line): pedals, learning.
    MidiIn([u8; 3]),
    /// A message from a foot controller (Bluetooth or USB MIDI).
    Pedal([u8; 3]),
    /// The keybed's mod wheel or aftertouch, for morphs.
    Control([u8; 3]),
    /// A controller or channel aftertouch from a USB MIDI device (`crate::ports`), for morphs
    /// and learning; notes too from a device with learned controls (`rig::midi::ControlMap`).
    /// As the device sent it (before its `rig::midi::Shape`).
    PortCc { port: u8, msg: [u8; 3] },
    /// A program change, or a bank select (CC 0, 32), from any MIDI input (Follow PC).
    PortProgram { port: u8, msg: [u8; 3] },
    /// A kit the render loop no longer uses, to be freed off the audio thread.
    Retire(usize),
    /// A pad hit on the Chop screen, with where the preview was (its own frames).
    Tap { pad: u8, velocity: u8, at: Option<u64> },
    /// A pad playing notes went down or up (1..=16), for its light.
    NotePad { pad: u8, down: bool },
    /// A sample pad was hit (0..64, its bank counted), so the pad board can show it.
    SamplePad(u8),
    /// Where the preview plays now (None: stopped).
    Playhead(Option<u64>),
    /// MAIN VOLUME is away from the level that plays and waits to be turned to it (that knob
    /// value, `live::volume`); None once it has taken over.
    VolumeWaiting(Option<u8>),
    /// Sequencer parts the render loop no longer uses, to be freed off the audio thread.
    RetireParts(usize),
    /// The slots the keys still sound (held notes, a held sustain pedal), when that changes.
    Held(u64),
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum SlotStatus {
    Empty,
    Loading,
    Ok,
    Stopped,
}

/// The plugin hosts, as the brain needs them. The engine's `HostManager` in the real thing, a
/// fake in tests.
pub trait Hosts {
    fn assign(&mut self, slot: usize, plugin: &Path, state: &PluginState);
    /// `assign`, with extra environment for the host (a device's kind).
    fn assign_with(&mut self, slot: usize, plugin: &Path, state: &PluginState, _env: &[(String, String)]) {
        self.assign(slot, plugin, state)
    }
    /// `assign_with`, saying whether the host is light: an effect (an FX rack, a sound's own
    /// chain, an effect plugin), not an instrument. Light hosts run beside the engine, so the big
    /// cores are the instruments' (2026-12-13).
    fn assign_as(&mut self, slot: usize, plugin: &Path, state: &PluginState, env: &[(String, String)], _light: bool) {
        self.assign_with(slot, plugin, state, env)
    }
    fn release(&mut self, slot: usize);
    fn status(&self, slot: usize) -> SlotStatus;
    /// One control request; None when the host cannot be reached.
    fn call(&mut self, slot: usize, req: Req) -> Option<Resp>;
    /// Memory the system can still give, in MB (MemAvailable). None when unknown: no limits then.
    fn mem_free_mb(&self) -> Option<u64> {
        None
    }
    /// The sound a restart of this slot's host should come back with (its latest saved state).
    fn remember(&mut self, _slot: usize, _state: &PluginState) {}
    /// The resident memory of the slot's host, MB. None when unknown: no tidying then.
    fn rss_mb(&self, _slot: usize) -> Option<u64> {
        None
    }
    /// Taking over hosts a previous brain left playing (a brain restart): every host asked for
    /// now is one that runs already, so none waits in the load queue (a slot not asked for before
    /// the takeover ends is let go).
    fn adopting(&self) -> bool {
        false
    }
    /// The slot's host's anonymous memory, MB (smaps_rollup `Anonymous`): its heap and what it
    /// wrote, which no other process shares. Another instance of the same plugin needs about
    /// this much again; its code and read-only file pages are shared with the first. None when
    /// unknown: `rss_mb` is used instead.
    fn anon_mb(&self, _slot: usize) -> Option<u64> {
        None
    }
    /// Restarts the slot's host with the state it was last told to remember.
    fn restart(&mut self, _slot: usize) {}
    /// Where the slot's host stands when the kernel must stop one for memory (its
    /// `oom_score_adj`): the higher, the sooner. Set again every few seconds and on each move.
    fn kill_order(&mut self, _slot: usize, _score: i32) {}
    /// The slots whose sounds play together, a bit each: the step playing now, and the next one.
    /// Their hosts go on different cores (`engine::balance::spread_step`).
    fn together(&mut self, _now: u64, _next: u64) {}
    /// The engine stats as they are now (None: not known here).
    fn engine_stats(&self) -> Option<RawStats> {
        None
    }
    /// The block's length and each slot's 99th-percentile time per block, µs: the cheap part
    /// of `engine_stats`, looked at every second.
    fn host_times(&self) -> Option<(u32, Vec<u32>)> {
        self.engine_stats().map(|r| (r.period_us, r.slots.iter().map(|s| s.p99_us).collect()))
    }
}

/// Seen 2026-12-08: browsing twelve presets of a large stage-keyboard plugin grew its host from about 570 MB to 1.2 GB
/// (the sample cache of every preset tried), and a restart with the same preset came back at
/// 570 MB. Ours: a host that has grown this much past its lean size...
pub const TIDY_GROWTH_MB: u64 = 300;
/// ...is restarted once it has not played the current step for this long (its tail is done)...
pub const TIDY_QUIET: Duration = Duration::from_secs(15);
/// ...looked at this often.
/// How long a shared send's effect plugin the next step does not use rings out (a long reverb or
/// delay) before its host stops. Ours (2026-12-14: send 3/4 tails were cut at a change).
pub const BUS_TAIL: Duration = Duration::from_secs(12);
const TIDY_EVERY: Duration = Duration::from_secs(5);
/// A sound's own chain that does not play the units it was given is given them again after
/// this long (`check_insert`).
pub const CHAIN_RECHECK: Duration = Duration::from_secs(5);

/// Seen 2026-12-07: one such host takes about 480 MB with its first program and grows to
/// about 1 GB as presets are browsed (its sample cache), and the unit has no swap. Since
/// 2026-12-08 such plugins are devices (always running, cache capped), so these guard only the
/// other plugins' instances. Seen: three devices leave about 0.7-0.9 GB. Ours: the song before is
/// kept warm only with this much free...
pub const WARM_NEEDS_MB: u64 = 800;
/// After the guard let songs go, they are loaded again (`Brain::rewarm`) no sooner than this...
pub const REWARM_AFTER: Duration = Duration::from_secs(60);
/// ...doubled each time the guard lets songs go again on the same song, up to this (a song
/// around that keeps running memory short would otherwise load and drop every minute).
pub const REWARM_MAX: Duration = Duration::from_secs(16 * 60);
/// ...and it looks this often.
pub const REWARM_EVERY: Duration = Duration::from_secs(30);
/// ...and below this, checked every tick, the warm songs are let go (the song before first).
pub const LOW_MB: u64 = 350;
/// A new sound first lets go of the warm songs, and is refused, when what it takes would leave
/// less than this free (9 Dec: a flat 500 MB refused a 50 MB MeowSynth on the song being played with 395 MB free)...
pub const FLOOR_MB: u64 = 150;
/// A gapless second copy of a device starts only when this much stays free after it (and after
/// the copies still loading). Seen 13 Dec: Domino's six second copies left about 250 MB and the
/// OOM killer took a piano. A margin, not a share of the unit's memory: 8 GB units get more copies.
pub const GAPLESS_MARGIN_MB: u64 = 600;
/// A slot stopped for crash-looping is started again (`Brain::revive`) no more often than this.
pub const REVIVE_EVERY: Duration = Duration::from_secs(30);
/// ...what it takes being what a running instance of its plugin holds, or else this.
pub const NEW_SOUND_MB: u64 = 150;
/// Hosts loading at once at most (`Brain::pump`); more wait their turn. Ours (2026-12-14).
pub const MAX_LOADS: usize = 2;

/// Where the brain's words go: the render thread, the DIN port, the surface lights.
pub trait Out {
    fn render(&mut self, c: ToRender);
    fn din(&mut self, bytes: &[u8]);
    fn led(&mut self, l: Led);
    /// The footswitch reads the wrong way round (a setting): lived reads the footswitch.
    fn footswitch_reversed(&mut self, _on: bool) {}
    /// A message to MIDI device `port` (`crate::ports`), outside the keys: a program change, a
    /// volume. DIN's go the way of `din`.
    fn midi(&mut self, port: u8, bytes: &[u8]) {
        if port == crate::zone::PORT_DIN {
            self.din(bytes);
        }
    }
}

/// A song held ready: its sounds and, per step id, the slot of each layer.
struct Loaded {
    sounds: SongSounds,
    slots: HashMap<String, Vec<usize>>,
    /// Edited since its file was written.
    edited: bool,
    /// Steps whose sounds are not placed yet (`load_song` with `first_only`): their slots are all
    /// `NO_SLOT` until `complete_song` places them, once the song is the one playing.
    waiting: Vec<String>,
}

/// How long a dropout keeps the engine light amber.
const DROPOUT_RECENT: Duration = Duration::from_secs(60);

/// An open panel: the slot whose plugin's skin it shows, the page and its Q-Link bank, and the
/// values of the parameters the page shows.
struct Panel {
    slot: usize,
    folder: PathBuf,
    skin: Arc<Skin>,
    tab: usize,
    params: Vec<PanelParam>,
}

pub struct Paths {
    pub sounds: PathBuf,
    pub plugins: PathBuf,
    pub set: PathBuf,
}

/// The Mixer page's meters from the render loop (`View::mix_peak`, `fx_peaks`, `spectrum`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MixMeters {
    pub mix_peak: f32,
    pub fx_peaks: [f32; 2],
    pub spectrum: Vec<f32>,
}

/// The meters held for the control socket's `Ask::Meters`: the highest per slot, out and limiter
/// reduction since its last reset, whether or not a screen is watching. Ours (2026-12-12).
#[derive(Debug, Clone, Default)]
pub(crate) struct HeldMeters {
    pub slots: Vec<f32>,
    pub out: f32,
    pub limit_db: f32,
}

/// What the next `edited()` marks as changed since its preset (`sounds::PresetRef`). Ours
/// (2026-12-09): most edits are the selected sound's; the few that are not say so first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Mark {
    /// The selected sound and the step.
    #[default]
    Selected,
    /// Only the step (a sound added, removed or muted, the step's FX).
    Step,
    /// Neither: not something a preset holds (song transpose, pads, Perform Q-Links).
    Nothing,
}

pub struct Brain {
    mark: Mark,
    paths: Paths,
    set: Set,
    pos: Position,
    loaded: HashMap<String, Loaded>,
    used: [bool; SLOTS],
    /// What a running slot holds, while that is known (assigned or saved since its last edit):
    /// a layer with the same plugin and state shares the slot instead of starting another.
    shapes: HashMap<usize, (String, PluginState)>,
    selected: usize,
    sections: Vec<Section>,
    /// The slot whose parameters `sections` describes.
    sections_for: Option<usize>,
    section: usize,
    /// The first section is the selected sound's quick page (`Layer::quick`).
    quick_on: bool,
    /// The selected sound's panel (its plugin's MPC skin), while it is open.
    panel: Option<Panel>,
    /// A device's own panel, while it is open (instead of `panel`).
    s4: Option<devpanel::S4Panel>,
    /// The next panel refresh reads the parameters only (a knob turned), not the list.
    s4_params_only: bool,
    /// Skins read so far, per plugin folder (None: it has none).
    skins: HashMap<PathBuf, Option<Arc<Skin>>>,
    /// Whether a plugin folder has a skin, looked at once (the view asks for every layer).
    skin_seen: std::cell::RefCell<HashMap<PathBuf, bool>>,
    /// Panel files looked for (`has_own_panel`), by path.
    panel_seen: std::cell::RefCell<HashMap<PathBuf, bool>>,
    page: usize,
    pages: usize,
    program: i32,
    preset: String,
    knobs: Vec<KnobView>,
    touched: u8,
    presets: Vec<String>,
    shift: bool,
    /// The keybed's octave move, -4..+3 (`Cmd::KeybedOctave`).
    keybed_oct: i8,
    learning: Option<Option<u8>>,
    /// The keys held now (`crate::zone::KeysDown::bits`), as the render thread last told.
    keys_down: [u64; 2],
    dirty_since: Option<Instant>,
    /// How much longer than `AUTOSAVE_AFTER` the next autosave waits: zero, or growing while
    /// writes keep failing (a full card), so they are tried again without a new edit.
    save_wait: Duration,
    /// Songs whose sounds file (and its backup) could not be read: never saved over, so the
    /// file can still be rescued. Played as empty until then.
    unreadable: HashSet<String>,
    /// Why global.json could not be read, if it could not: then it is never saved over.
    global_unreadable: Option<String>,
    plugins: Vec<String>,
    /// Installed effect plugins (`list_effects`), for a sound's FX plugins and the racks.
    effects: Vec<String>,
    /// The installed plugins that take the line in as their audio in (`sounds::takes_line_in`).
    line_in_plugins: Vec<String>,
    line_db: f32,
    limiter: bool,
    boost_db: f32,
    hpf_hz: u16,
    mono: sounds::MonoMode,
    light: bool,
    text_size: u8,
    /// Scenes in use (`sounds::Global::scenes`).
    scenes: bool,
    /// Simple mode (`sounds::Global::simple`) and the songs whose Play page shows their chords.
    simple: bool,
    notes_songs: Vec<String>,
    /// The Play page's wheel: the preset it has turned to, loaded on a push (None: not browsing).
    browse: Option<i32>,
    /// A preset picked while browsing, loaded once browsing rests (`rest`).
    rest: Option<(rest::Rested, Instant)>,
    /// Presets being tried one by one on the current step (`trying`).
    trying: Option<trying::Trying>,
    /// The step playing now lent empty for building sounds (`scratch`).
    scratch: Option<scratch::Scratch>,
    scratch_epoch: u64,
    /// The Play page's FX row is open: Q1-Q4 turn reverb and delay for the lit sounds.
    play_fx: bool,
    /// Q4 ticks on the FX row toward the delay's next note value.
    fx_time_ticks: i32,
    /// The slot the Play page last looked for hero knobs on (`rig::panel::Panel::hero`).
    hero_for: Option<usize>,
    /// Sequencer in use (`sounds::Global::sequencer`).
    sequencer: bool,
    /// The top bar's ? key hidden (`sounds::Global::hide_help`).
    hide_help: bool,
    /// The soloed sounds, by slot (a MIDI out layer, which has no slot, by `OUT_SOLO` plus its
    /// place in the step): with any of the step's on, only those play. Not saved.
    solo: std::collections::HashSet<usize>,
    limit_db: f32,
    mix: MixMeters,
    /// Meters held for `Ask::Meters` (`hold_meters`).
    held: HeldMeters,
    eq: [f32; 3],
    message: String,
    /// The slot whose "… loading" `message` shows: the message goes once that slot's host is in.
    loading_msg: Option<usize>,
    /// The screen's page, and a page the hardware asked for.
    screen: String,
    /// A value tapped on the screen that the big wheel turns: the command with `%D`, and the step.
    wheel: Option<(String, f32)>,
    screen_ask: String,
    screen_seq: u32,
    /// Help is open on the screen (`Cmd::Help`): the MPC's buttons and pads explain themselves
    /// instead of acting, until this time (help that is never closed, a screen that died with it
    /// open, must not leave the buttons dead).
    help_until: Option<Instant>,
    /// Something in the view changed since the last `take_view`.
    changed: bool,
    mem_checked: Option<Instant>,
    /// The Perform page's Q-Links as they read now.
    perform: Vec<KnobView>,
    /// SHIFT was down when this Q-Link was touched and it has not turned since: a pin on release.
    pin_touch: Option<u8>,
    /// Per Q-Link: what its last turn moved, and the share of a tick that a stepped parameter
    /// has not yet taken (`Brain::nudge`).
    carry: [knobs::Carry; 4],
    /// How fast each Q-Link turns, for its acceleration.
    accel: accel::Accel,
    /// What each tick of the Q-Link turn being handled moves, in whole steps (`accel`); 1 for a
    /// turn from the screen or a remote.
    knob_gain: f32,
    /// Each slot's preset name as last read, for the layers not selected.
    names: HashMap<usize, String>,
    mem_free: Option<u64>,
    dropouts: u64,
    dropout_at: Option<Instant>,
    /// Blocks each slot's host has missed so far, as the render loop counts them.
    late: [u64; SLOTS],
    /// Of those, the ones heard (`Engine::missed_heard`): what the warning and the screen count.
    late_heard: [u64; SLOTS],
    /// Of those, the ones since `late_at`'s minute began, and when a host was last late.
    late_lately: [u64; SLOTS],
    late_at: Option<Instant>,
    late_who: String,
    /// The engine stats sheet, while it is open.
    stats_sheet: Option<stats::StatsSheet>,
    /// Level match: the songs' levels and what was measured of them (`levels`).
    levels: levels::Levels,
    /// The too-heavy watch (`stats::Heavy`).
    heavy: stats::Heavy,
    /// What the current step plays (the render thread's mask).
    current_mask: u64,
    /// When each slot last played the current step.
    heard_at: HashMap<usize, Instant>,
    /// The slots the keys still sound (`FromRender::Held`): kept in the mix by `quiet_idle`.
    keys_held: u64,
    /// Sounds of songs let go while their keys still held them (a jump past the next song):
    /// kept running until let go and rung out (`end_lingering`).
    lingering: Vec<usize>,
    /// `prune` kept a device the keys held: pruned again once they let go (`end_lingering`).
    prune_on_release: bool,
    /// When the memory guard last let songs go (`rewarm` waits a while after it).
    short_at: Option<Instant>,
    /// How often in a row the guard let songs go on the song `short_pos` (`rewarm` waits longer each time).
    short_count: u32,
    short_pos: Option<usize>,
    rewarm_checked: Option<Instant>,
    /// When each crash-looped slot was last started again (`revive`).
    revived_at: HashMap<usize, Instant>,
    /// Songs that share a device with a gapless neighbour for want of memory (`free_device`):
    /// their change is not gapless.
    gapless_shared: std::collections::HashSet<String>,
    /// Slots set to no level and no sends by `quiet_idle`, until a step plays them again.
    muted: u64,
    /// Slots whose host took a new sound (`assign`) and whose audio input nothing has set since:
    /// `quiet_idle` gives them none. The engine keeps a slot's input across hosts, so a slot that
    /// was a sound's own chain and then took a sound loaded ahead still took the chain's bus,
    /// and the audio of a chain playing now kept that host awake. Seen 16 Dec 2026: Fix You's
    /// organs, loaded ahead, ran at 7 to 10% CPU while Maniac played, instead of about 1%.
    input_unset: std::cell::Cell<u64>,
    /// The audio bus each slot takes, as last set (`set_input`): the stats sheet shows it.
    inputs: std::cell::Cell<[Option<u8>; SLOTS]>,
    /// Each running host's lean size, MB: measured after it starts, before it is browsed.
    rss_base: HashMap<usize, u64>,
    /// What each device held (unshared, MB) when first measured after its host started: a device
    /// that grows well past it is started afresh when next handed a sound out of play (`give_device`).
    device_base: HashMap<usize, u64>,
    /// Inside `ready_ahead`: devices handed a sound are out of play.
    readying: bool,
    /// The plugin each slot was last started with (`assign`): what a slot still loading will
    /// take, for `loading_mb`. A released slot keeps its entry until it is started again; only
    /// slots in use and loading are read.
    slot_plugin: HashMap<usize, String>,
    /// `free_memory` let a warm song go since this was last cleared.
    went_short: bool,
    /// The song before is being loaded (`hold_around`): `free_memory` keeps the next song, and
    /// a sound that does not fit sets `refused` instead of a message.
    protect_next: bool,
    refused: bool,
    /// Hosts waiting to start (`Brain::pump`), in the order asked.
    queue: Vec<memory::Queued>,
    /// The song whose sounds are being placed (`load_song`, `complete_song`): what a host queued
    /// now is for.
    loading_song: Option<String>,
    /// The most a first instance of each plugin was seen to hold (RSS), MB: what one takes when
    /// none runs to measure (`need_mb`).
    learned_mb: HashMap<String, u64>,
    tidy_checked: Option<Instant>,
    /// The devices running, by plugin ("Stage Piano"): those `Global::devices` starts with the
    /// show, then any a step needed more of. Device d runs on slot `device_slot[d]`, all night.
    devices: Vec<String>,
    device_slot: Vec<usize>,
    /// The devices the song being loaded has taken so far: not yet in `loaded`, kept by `prune`.
    claimed: HashSet<usize>,
    /// `Global::devices` as loaded (or the table's), written back unchanged.
    devices_cfg: Vec<String>,
    /// Which plugins are devices and which is the FX rack (`devices.json`).
    devtab: DeviceTable,
    /// Why `devices.json` could not be read, shown at start.
    devtab_unreadable: Option<String>,
    fx: rig::sounds::Fx,
    /// The FX racks: the slot each runs on, its units as saved, what its units are ("Hall ·
    /// Delay"), and which one the Sound page edits instead of the selected layer.
    rack_slot: Vec<usize>,
    racks_cfg: Vec<PluginState>,
    rack_names: Vec<String>,
    /// Each rack's bypassed units (`sounds::Global::rack_kept`); no longer used since racks are
    /// per step (`StepFx::rack_kept`), kept so the global file keeps what it had.
    rack_kept: Vec<Vec<u16>>,
    /// The units each rack was last given (the current step's, or `fxunits::clean_state`).
    rack_given: Vec<PluginState>,
    /// The units of the chain the Sound page edits, by type, as last read; empty otherwise.
    chain_types: Vec<usize>,
    editing_rack: Option<usize>,
    rack_dirty: bool,
    /// The racks' names have been read since they started.
    racks_read: bool,
    /// The sounds' own chains: a sound's slot -> the rack slot it plays through and its bus;
    /// the units each rack was last given; each rack's units as text.
    inserts: HashMap<usize, (usize, usize)>,
    insert_given: HashMap<usize, PluginState>,
    insert_names: HashMap<usize, String>,
    /// Each chain's host since it was given its units, or last given them again (`check_insert`).
    insert_at: HashMap<usize, Instant>,
    /// The Sound page edits the selected sound's own chain.
    editing_insert: bool,
    /// The Sound page edits the selected sound's FX plugin at this place (`Layer::fx_plugins`).
    editing_fx: Option<usize>,
    /// The FX plugin hosts of each sound's slot, in its chain's order.
    /// Per sound slot, aligned with its `fx_plugins` (None: one that could not start).
    fx_hosts: HashMap<usize, Vec<Option<fxplugins::FxHost>>>,
    /// The Sound page shows shared send `fx_bus`'s effects board (send 3 is 0) instead of the
    /// selected sound's: `editing_fx` and `editing_rack` are that send's then.
    fx_bus: Option<usize>,
    /// The FX plugin hosts of each shared send, aligned with its `StepFx::bus_plugins`.
    bus_hosts: Vec<Vec<Option<fxplugins::FxHost>>>,
    /// Shared sends' FX plugin hosts the step no longer uses, ringing out their tails until the
    /// time beside each (`BUS_TAIL`), then stopped (`end_tails`).
    bus_tails: Vec<(fxplugins::FxHost, Instant)>,
    /// Per rack, a spare host holding the next position's units (slot, units), and the old rack
    /// hosts ringing out with sounds that left (`racktails`).
    rack_spare: Vec<Option<(usize, PluginState)>>,
    /// Earliest time a recycled rack spare may take `SetState` after being muted (`end_rack_tail`),
    /// so its 50 ms ramp-down finishes before `SetState` pauses its audio thread.
    rack_spare_ready_at: HashMap<usize, Instant>,
    rack_tails: Vec<racktails::RackTail>,
    /// The sounds of the step being left, noted at a move (`note_leaving`); empty otherwise.
    leaving: Vec<racktails::Leaving>,
    /// Each shared send's return level on the step being left, dB (with `leaving`).
    leaving_db: Vec<f32>,
    /// The step's reverb and delay ringing out with sounds that left (`racktails`), and the FX
    /// units' values as last sent (`render_fx`).
    fx_tail: Option<racktails::FxTail>,
    /// The sends of sounds that left and feed tails: slot -> (last stage, sends).
    left_sends: HashMap<usize, (usize, [f32; SENDS])>,
    /// Slots `ready_ahead` wants muted before calling `SetState`, drained by `quiet_idle`, and
    /// the earliest time each may take `SetState` after muting (twice the 50 ms gain ramp).
    pending_mute: u64,
    device_ready_at: HashMap<usize, Instant>,
    /// When the last move was: a rack's spare starts only once it has settled (`ready_racks`).
    moved_at: Option<Instant>,
    fx_sent: std::cell::Cell<Option<racktails::FxSent>>,
    /// The FX rack plugin's unit types (`fxunits::TYPES`, 0 Off) on each rack or own-chain slot,
    /// as last read, for the boards.
    unit_kinds: HashMap<usize, Vec<usize>>,
    /// Whose sound each device holds now: (song, step).
    device_owner: HashMap<usize, (String, String)>,
    /// The initial `PluginState` each freshly assigned slot was spawned with: consumed by
    /// `give_device` so a newly spawned host does not reload the exact same 80–170 MB program a
    /// second time via `SetState` the moment it reaches `HostState::Running`.
    assigned_state: HashMap<usize, PluginState>,
    /// Devices edited since they took their owner's sound: read back before they move on.
    device_dirty: std::collections::HashSet<usize>,
    /// Devices and FX racks whose host could not take their state yet (still loading): it is
    /// sent once the host is in (`poll_hosts`).
    pending_state: HashMap<usize, PluginState>,
    /// When each slot was last heard above `HEARD_LEVEL` (`hold_meters`): a device still
    /// sounding keeps its sound (`gapless`).
    sounded: Vec<Option<Instant>>,
    /// Slots of the current step muted by a Scene I/II switch while held or sounding: they stop
    /// taking new notes (`keyed`) but keep their gain and sends until released and quiet.
    scene_ringing: u64,
    load_pct: u32,
    /// The song the Perform Q-Links were last read in (Keep value works within a song).
    perform_song: Option<usize>,
    /// REC: controllers from MIDI IN are kept in the selected MIDI out layer's `send`.
    learning_cc: bool,
    pedals: rig::pedals::Pedals,
    /// The expression pedal: where it is (0 heel .. 1 toe, at the toe until it moves), its
    /// controller, and whether the next controller moved is learned as it.
    expression: f32,
    expression_cc: u8,
    expression_learning: bool,
    /// The tempo each slot's plugin was last told, BPM.
    tempo_told: HashMap<usize, f64>,
    /// TAP TEMPO: the taps so far, and the tempo they gave for a song (its setlist id).
    taps: Vec<Instant>,
    tapped: Option<(String, f64)>,
    /// The FX units need rendering again (a tapped tempo moved the delay).
    fx_due: bool,
    /// MIDI clock out on (`sounds::Global::clock_out`).
    clock_out: bool,
    /// The footswitch reads the wrong way round (`sounds::Global::footswitch_reversed`).
    footswitch_reversed: bool,
    /// The pads play notes (`sounds::Global::pads_on`; None: the MPC's default, `keyless`), how,
    /// the bank they play (0..8, A-H; the render loop's `PadRouter::note_bank`, kept in step by
    /// the same PAD BANK presses), the layout last sent, and the pads held down (bits, lit).
    pads_on: Option<bool>,
    pads: rig::sounds::PadPerform,
    pads_keyless: bool,
    note_bank: u8,
    pad_layout_sent: Option<crate::pads::PadLayout>,
    note_pads_held: u16,
    /// Chord and key detection from the notes played (`sounds::Global::chord_detect`).
    chord_detect: bool,
    /// The key heard, the chord held, the locks sent (`harmony`).
    harmony: harmony::Harmony,
    /// Where tempo following listens (`sounds::Global::tempo_source`).
    tempo_source: sounds::TempoSource,
    /// The drummer's tempo, per step (`follow`).
    following: follow::Following,
    /// How song edits are kept (`sounds::SaveMode`).
    save_mode: SaveMode,
    /// A panic was caught since the last save by hand (`fault`): autosave holds off, since what
    /// it would write may be half changed, and each save overwrites the one backup.
    faulted: bool,
    /// Where a vocoder's voice comes from (`sounds::Global::voice_in`).
    voice_in: rig::sounds::VoiceIn,
    /// The USB audio input plugged in now (`crate::usbaudio`), and its peak as last told.
    usb_audio: Option<String>,
    usb_peak: f32,
    /// Without autosave: the edits of songs let go before they were saved, kept until Save,
    /// Revert or shutdown, and used when the song is loaded again.
    unsaved: HashMap<String, SongSounds>,
    /// The power button's "Power off?" prompt, and the countdown last shown.
    power: crate::power::Prompt,
    power_left: u8,
    /// The preset library as the screen lists it (read at start and when it changes).
    library: Vec<rig::proto::PresetView>,
    /// The next view carries the library (it changed, or a screen said Hello).
    library_send: bool,
    /// The plugin and preset lists as the screen last got them (None: send them).
    lists_sent: Option<(Vec<String>, Vec<String>, Vec<String>)>,
    /// The song and tempo the MIDI clock was last started or set for (None: stopped).
    clock_told: Option<(String, f64)>,
    /// Where each morph source is (`MorphSource::index`), 0..1, and which moved since their
    /// morphs were last applied.
    morph_pos: HashMap<sounds::MorphSource, f32>,
    morph_due: std::collections::HashSet<sounds::MorphSource>,
    /// Morph learn waits for a controller on an external MIDI port to become its source.
    morph_learn_cc: bool,
    /// Morph learn: the Sound page's edits set the end of this source's morphs (`Cmd::MorphLearn`).
    morph_learn: Option<sounds::MorphSource>,
    /// The selected sound's morphs and its racks' as the Sound page lists them.
    morph_views: Vec<rig::proto::MorphView>,
    /// The rotary speakers were last switched to fast, and each device's speed parameter.
    rotary_fast: bool,
    /// ARP is held (its Q-Links shape the arp) and whether a Q-Link was turned meanwhile.
    arp_held: bool,
    arp_turned: bool,
    /// Q-Link detents toward the next stepped arp value.
    arp_acc: [i32; 4],
    /// MIDI files the ARP tab can take a lane from, the one picked, its parsed contents, and the
    /// bar the figure starts from.
    arp_midi: Vec<(std::path::PathBuf, String)>,
    arp_midi_pick: Option<(usize, rig::smf::Smf)>,
    /// The sequencer (`brain::parts`).
    seq: parts::Seq,
    arp_midi_bar: u32,
    /// The song, tempo, Grid, swing and meter (beats, unit) the transport was last told.
    transport_told: Option<(String, f64, bool, f32, (u8, u8))>,
    /// Each host's rotary speed parameter, once asked (`rotary_speed`); None: it has none.
    rotary_param: HashMap<usize, Option<RotarySpeed>>,
    /// The step is on scene II (when it has one). Ours: every step starts on scene I.
    scene_ii: bool,
    /// The sample screens' state (`crate::desk`).
    desk: crate::desk::Desk,
    /// What the pads do now, whether the render thread was told yet, and the pads last sent as a
    /// kit (with whether it was the chop kit).
    pad_role: crate::pads::PadRole,
    pad_role_sent: bool,
    kit_sent: Option<(Vec<rig::samples::PadAssign>, bool, PadTimeKey)>,
    /// The sample pads playing and waiting for their boundary (a bit per pad), the bank the pads
    /// show, and whether waiting pads are lit in this half of their blink.
    pad_state: ([u64; 2], u8, bool),
    /// The pad the pad board shows (0..64).
    board_selected: u8,
    /// MIDI devices, the aux keyboard and the MIDI out layers (`midi`).
    midi: midi::MidiState,
}

impl Brain {
    pub fn new(paths: Paths, set: Set, pos: Position) -> Brain {
        let (devtab, devtab_unreadable) = match DeviceTable::load(paths.sounds.parent().unwrap_or(Path::new("."))) {
            Ok(t) => (t, None),
            Err(e) => (DeviceTable::default().with_default_rack(), Some(e)),
        };
        let plugins = offer(&devtab, list_plugins(&paths.plugins));
        let effects = effects_of(&devtab, &paths.plugins);
        let line_in_plugins = line_in_plugins(&paths.plugins, &plugins);
        let pos = set.clamp_position(pos);
        rig::sounds::sweep_temp(&paths.sounds);
        let (global, global_unreadable) = match rig::sounds::Global::load_checked(&paths.sounds) {
            Ok(g) => (g, None),
            Err(e) => (rig::sounds::Global::default(), Some(e)),
        };
        let sounds_dir = paths.sounds.clone();
        Brain {
            paths,
            set,
            pos,
            loaded: HashMap::new(),
            used: [false; SLOTS],
            shapes: HashMap::new(),
            selected: 0,
            sections: Vec::new(),
            sections_for: None,
            section: 0,
            quick_on: false,
            panel: None,
            s4: None,
            s4_params_only: false,
            skins: HashMap::new(),
            skin_seen: Default::default(),
            panel_seen: Default::default(),
            page: 0,
            pages: 0,
            program: 0,
            preset: String::new(),
            knobs: Vec::new(),
            touched: 0,
            mark: Mark::Selected,
            presets: Vec::new(),
            shift: false,
            keybed_oct: 0,
            learning: None,
            keys_down: [0; 2],
            dirty_since: None,
            save_wait: Duration::ZERO,
            unreadable: HashSet::new(),
            global_unreadable,
            plugins,
            effects,
            line_in_plugins,
            line_db: global.line_db,
            limiter: global.limiter,
            boost_db: engine::volume::boost_step(global.boost_db),
            hpf_hz: sounds::snap_hpf_hz(global.hpf_hz),
            mono: global.mono,
            light: global.light,
            text_size: global.text_size.min(2),
            scenes: global.scenes,
            simple: global.simple,
            notes_songs: global.notes_songs.clone(),
            browse: None,
            rest: None,
            trying: None,
            scratch: None,
            scratch_epoch: 0,
            play_fx: false,
            fx_time_ticks: 0,
            hero_for: None,
            sequencer: global.sequencer,
            hide_help: global.hide_help,
            solo: Default::default(),
            limit_db: 0.0,
            mix: MixMeters::default(),
            held: HeldMeters::default(),
            eq: global.eq,
            message: String::new(),
            loading_msg: None,
            screen: "perform".into(),
            wheel: None,
            screen_ask: String::new(),
            screen_seq: 0,
            help_until: None,
            changed: true,
            mem_checked: None,
            perform: vec![KnobView::default(); PERFORM_KNOBS],
            pin_touch: None,
            carry: Default::default(),
            accel: accel::Accel::default(),
            knob_gain: 1.0,
            names: HashMap::new(),
            mem_free: None,
            dropouts: 0,
            dropout_at: None,
            late: [0; SLOTS],
            late_heard: [0; SLOTS],
            late_lately: [0; SLOTS],
            late_at: None,
            late_who: String::new(),
            stats_sheet: None,
            levels: levels::Levels::load(&sounds_dir),
            heavy: stats::Heavy::default(),
            current_mask: 0,
            heard_at: HashMap::new(),
            keys_held: 0,
            lingering: Vec::new(),
            prune_on_release: false,
            short_at: None,
            short_count: 0,
            short_pos: None,
            rewarm_checked: None,
            revived_at: HashMap::new(),
            gapless_shared: Default::default(),
            muted: 0,
            input_unset: Default::default(),
            inputs: std::cell::Cell::new([None; SLOTS]),
            rss_base: HashMap::new(),
            device_base: HashMap::new(),
            readying: false,
            slot_plugin: HashMap::new(),
            went_short: false,
            protect_next: false,
            refused: false,
            queue: Vec::new(),
            loading_song: None,
            learned_mb: HashMap::new(),
            tidy_checked: None,
            devices: Vec::new(),
            device_slot: Vec::new(),
            claimed: HashSet::new(),
            devices_cfg: global.devices.clone().unwrap_or_else(|| devtab.default_devices()),
            devtab,
            devtab_unreadable,
            fx: global.fx,
            rack_slot: Vec::new(),
            racks_cfg: global.racks.iter().take(sounds::MAX_RACKS).cloned().collect(),
            rack_names: Vec::new(),
            rack_kept: global.rack_kept.clone(),
            rack_given: Vec::new(),
            chain_types: Vec::new(),
            editing_rack: None,
            rack_dirty: false,
            racks_read: false,
            inserts: HashMap::new(),
            insert_given: HashMap::new(),
            insert_names: HashMap::new(),
            insert_at: HashMap::new(),
            editing_insert: false,
            editing_fx: None,
            fx_hosts: HashMap::new(),
            fx_bus: None,
            bus_hosts: Vec::new(),
            bus_tails: Vec::new(),
            rack_spare: Vec::new(),
            rack_spare_ready_at: HashMap::new(),
            rack_tails: Vec::new(),
            leaving: Vec::new(),
            leaving_db: Vec::new(),
            fx_tail: None,
            left_sends: HashMap::new(),
            pending_mute: 0,
            device_ready_at: HashMap::new(),
            moved_at: None,
            fx_sent: Default::default(),
            unit_kinds: HashMap::new(),
            device_owner: HashMap::new(),
            assigned_state: HashMap::new(),
            device_dirty: std::collections::HashSet::new(),
            pending_state: HashMap::new(),
            sounded: vec![None; SLOTS],
            scene_ringing: 0,
            load_pct: 0,
            perform_song: None,
            learning_cc: false,
            pedals: rig::pedals::Pedals::new(global.pedals.clone()),
            expression: 1.0,
            expression_cc: global.expression_cc,
            expression_learning: false,
            tempo_told: HashMap::new(),
            taps: Vec::new(),
            tapped: None,
            fx_due: false,
            clock_out: global.clock_out,
            footswitch_reversed: global.footswitch_reversed,
            pads_on: global.pads_on,
            pads: global.pads,
            pads_keyless: false,
            note_bank: crate::pads::NOTE_BANK_HOME,
            pad_layout_sent: None,
            note_pads_held: 0,
            chord_detect: global.chord_detect,
            harmony: harmony::Harmony::default(),
            tempo_source: global.tempo_source,
            following: follow::Following::default(),
            save_mode: global.save_mode(),
            faulted: false,
            voice_in: global.voice_in,
            usb_audio: None,
            usb_peak: 0.0,
            unsaved: HashMap::new(),
            power: crate::power::Prompt::new(),
            power_left: 0,
            library: Vec::new(),
            library_send: true,
            lists_sent: None,
            clock_told: None,
            // Every source at rest until it moves, the pedal too: a step plays its sounds as set
            // when no pedal is plugged in, as stage pianos do.
            morph_pos: HashMap::new(),
            morph_due: Default::default(),
            morph_learn_cc: false,
            morph_learn: None,
            morph_views: Vec::new(),
            rotary_fast: false,
            arp_held: false,
            arp_turned: false,
            arp_acc: [0; 4],
            arp_midi: Vec::new(),
            arp_midi_pick: None,
            seq: Default::default(),
            arp_midi_bar: 1,
            transport_told: None,
            rotary_param: HashMap::new(),
            scene_ii: false,
            desk: crate::desk::Desk::new(samples::Library::beside(&sounds_dir), sounds_dir.with_file_name("inbox")),
            pad_role: crate::pads::PadRole::Steps,
            pad_role_sent: false,
            kit_sent: None,
            pad_state: ([0; 2], 0, false),
            board_selected: 0,
            midi: midi::MidiState::new(&global),
        }
    }

    /// An MPC without keys (a profile without `keys`, `common::device::Profile`): the pads play notes until the
    /// player picks otherwise (SHIFT + 16 LEVELS). Call before `start`.
    pub fn set_pads_keyless(&mut self, keyless: bool) {
        self.pads_keyless = keyless;
    }

    /// On an MPC without keys (a profile without `keys`, `common::device::Profile`), a MIDI keyboard plugged in
    /// plays the main sounds until the player gives it other roles.
    pub fn set_keyless(&mut self, keyless: bool) {
        self.midi.keyless = keyless;
        self.changed = true;
    }

    /// Shows `what` on the screen's message line.
    pub fn say(&mut self, what: &str) {
        self.message = what.to_string();
        self.changed = true;
    }

    pub fn position(&self) -> Position {
        self.pos
    }

    /// Start: load the songs around the position and apply its step.
    pub fn start(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.read_library();
        o.render(ToRender::LineGain(db_to_gain(self.line_db)));
        o.render(ToRender::Limiter(self.limiter));
        o.render(ToRender::Boost(self.boost_db));
        o.render(ToRender::Eq(self.eq));
        o.render(ToRender::Hpf(self.hpf_hz as f32));
        o.render(ToRender::Mono(mono_code(self.mono)));
        o.render(ToRender::KeybedOctave(self.keybed_oct));
        self.tell_port_roles(o);
        self.start_devices(h);
        self.start_racks(h, o);
        self.go(self.pos, h, o);
        if let Some(e) = &self.devtab_unreadable {
            self.message = format!("No devices: {e}");
            self.changed = true;
        }
    }

    /// Some sound of the step is soloed.
    fn soloing(&self) -> bool {
        self.cur_layers().is_some_and(|(ls, slots)| ls.iter().zip(slots).enumerate().any(|(i, (l, &s))| self.solo.contains(&solo_key(i, l, s))))
    }

    /// The solo keys of the step's MIDI out layers, moved as the layer at `i` is removed (None) or
    /// moved to `to`, so a solo stays on its layer.
    fn move_out_solos(&mut self, i: usize, to: Option<usize>) {
        let keys: Vec<usize> = self.solo.iter().copied().filter(|&k| k >= OUT_SOLO).collect();
        for k in keys {
            self.solo.remove(&k);
            let j = k - OUT_SOLO;
            let moved = match to {
                None if j == i => continue,
                None if j > i => j - 1,
                None => j,
                Some(t) if j == i => t,
                Some(t) if i < t && j > i && j <= t => j - 1,
                Some(t) if t < i && j >= t && j < i => j + 1,
                Some(_) => j,
            };
            self.solo.insert(OUT_SOLO + moved);
        }
    }

    /// Sets the audio slot `s` takes (None: none).
    pub(super) fn set_input(&self, s: usize, bus: Option<u8>, o: &mut dyn Out) {
        self.input_unset.set(self.input_unset.get() & !(1u64 << s));
        self.note_input(s, bus);
        o.render(ToRender::Input { slot: s as u8, bus });
    }

    fn note_input(&self, s: usize, bus: Option<u8>) {
        let mut all = self.inputs.get();
        if let Some(x) = all.get_mut(s) {
            *x = bus;
        }
        self.inputs.set(all);
    }

    /// The level and sends of the sound on slot `s`: straight to the mix, or, with its own
    /// chain, all of it into the chain, whose output then has the level's sends.
    fn route(&self, s: usize, layer: &Layer, o: &mut dyn Out) {
        let mut layer = layer.on_scene(self.on_ii());
        // A layer muted by a Scene I/II switch while notes were held or sounding keeps its audio
        // routing until released and quiet (`quiet_idle`), while `keyed` stops sending new notes.
        if layer.mute && s < 64 && self.scene_ringing & (1u64 << s) != 0 {
            layer.mute = false;
        }
        if self.soloing() && !self.solo.contains(&s) {
            layer.mute = true;
        }
        let layer = &layer;
        // A sound heard only through the racks (a layer whose effects a rack runs) plays dry
        // when none of the racks it sends to runs, instead of going silent.
        let racks_only = layer.racks_only && layer.rack_sends.iter().enumerate().any(|(r, &g)| g > 0.0 && self.bus_live(r));
        o.render(ToRender::Trim { slot: s as u8, gain: layer.expression_gain(self.expression) });
        self.set_input(s, self.audio_bus(layer), o);
        // The stages after the sound, each taking the one before as its audio in: its own chain
        // (a rack), then its FX plugins that are on. (slot, the bus it takes.)
        let mut stages: Vec<(usize, usize)> = Vec::new();
        if layer.insert.is_some() {
            stages.extend(self.inserts.get(&s).copied());
        }
        let fx = self.fx_chain(s, layer);
        stages.extend(fx.iter().copied());
        // FX plugins it goes around (off, or not its own any more) are silent.
        for x in self.fx_hosts.get(&s).into_iter().flatten().flatten().filter(|x| !fx.iter().any(|&(f, _)| f == x.slot)) {
            o.render(ToRender::Gain { slot: x.slot as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: x.slot as u8, sends: [0.0; SENDS] });
        }
        let Some(&(last, _)) = stages.last() else {
            o.render(ToRender::Gain { slot: s as u8, gain: if racks_only { 0.0 } else { layer.gain() } });
            o.render(ToRender::Sends { slot: s as u8, sends: Self::sends_of(layer) });
            return;
        };
        // The sound into the first stage at its level; every stage into the next one as it is.
        let mut from = s;
        let mut gain = layer.gain();
        for &(slot, bus) in &stages {
            let mut into = [0.0; SENDS];
            into[bus] = gain;
            o.render(ToRender::Gain { slot: from as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: from as u8, sends: into });
            from = slot;
            gain = 1.0;
        }
        o.render(ToRender::Gain { slot: last as u8, gain: if racks_only { 0.0 } else { 1.0 } });
        // The chain's input already has the sound's level.
        let raw = Layer { mute: false, level_db: 0.0, ..layer.clone() };
        o.render(ToRender::Sends { slot: last as u8, sends: Self::sends_of(&raw) });
    }

    /// An edited device's sound, written into the layer of the step that owns it.
    fn read_back(&mut self, s: usize, h: &mut dyn Hosts) {
        if self.device_dirty.remove(&s) && !self.pending_state.contains_key(&s) {
            if let Some((g, step)) = self.device_owner.get(&s).cloned() {
                if let Some(Resp::State { state: was }) = h.call(s, Req::GetState) {
                    if let Some(l) = self.loaded.get_mut(&g) {
                        if let (Some(st), Some(slots)) = (l.sounds.steps.get_mut(&step), l.slots.get(&step)) {
                            if let Some(i) = slots.iter().position(|&x| x == s) {
                                st.layers[i].state = was;
                                l.edited = true;
                            }
                        }
                    }
                }
            }
        }
    }

    fn song(&self) -> Option<&Song> {
        self.set.song(self.pos.song)
    }

    /// The song's step ids in sequence order; a song without steps is one step, `WHOLE_SONG`.
    fn sequence(song: &Song) -> Vec<String> {
        if song.step_sequence.is_empty() {
            vec![WHOLE_SONG.to_string()]
        } else {
            song.step_sequence.clone()
        }
    }

    fn step_id(&self) -> Option<String> {
        let song = self.song()?;
        Self::sequence(song).get(self.pos.step).cloned()
    }

    /// The step whose sounds play now (this one or the one it shares).
    fn source(&self) -> Option<String> {
        let song = self.song()?;
        let l = self.loaded.get(&song.song_id)?;
        l.sounds.source_step(&Self::sequence(song), self.pos.step).map(|s| s.to_string())
    }

    /// Switches every rotary speaker between slow and fast: each device's Rotary Speed, the
    /// Speed of every Rotary unit in the racks and the sounds' own chains, and the rotary of
    /// every plugin that has one (`rotary_speed`: an organ's Leslie knob, a Leslie effect).
    /// Ours (2026-12-16): sounds held ready for the next song switch too, so the speed carries
    /// on as a real rotary's would.
    fn rotary(&mut self, h: &mut dyn Hosts) {
        self.rotary_fast = !self.rotary_fast;
        let want = if self.rotary_fast { "Fast" } else { "Slow" };
        let chains: Vec<usize> = self.rack_slot.iter().copied().chain(self.inserts.values().map(|&(r, _)| r)).collect();
        // Devices first, then every other host that plays: sounds, their effects, the sends' effects.
        let mut hosts: Vec<usize> = self.device_slot.iter().copied().filter(|&s| s != NO_SLOT).collect();
        let mut others: Vec<usize> = self
            .slot_plugin
            .keys()
            .copied()
            .filter(|&s| s < SLOTS && self.used[s] && !chains.contains(&s) && !hosts.contains(&s) && !self.is_rack_extra(s))
            .collect();
        others.sort_unstable();
        hosts.extend(others);
        let mut speeds: Vec<(usize, i32, f32)> = Vec::new();
        for s in hosts {
            if !self.rotary_param.contains_key(&s) {
                // Asked once per host, when it is up: one still loading or down is asked next time.
                if h.status(s) != SlotStatus::Ok {
                    continue;
                }
                let Some(Resp::Params { params }) = h.call(s, Req::Params { first: 0, count: 4096 }) else { continue };
                let plugin = self.slot_plugin.get(&s).map_or("", |p| p.as_str());
                let found = rotary_speed(plugin, &params).and_then(|r| match r.values {
                    Some(_) => Some(r),
                    None => {
                        let was = params.iter().find(|p| p.index == r.index).map_or(0.0, |p| p.value);
                        rotary_values(h, s, r.index, was).map(|v| RotarySpeed { index: r.index, values: Some(v) })
                    }
                });
                self.rotary_param.insert(s, found);
            }
            if let Some(Some(RotarySpeed { index, values: Some((slow, fast)) })) = self.rotary_param.get(&s) {
                speeds.push((s, *index, if self.rotary_fast { *fast } else { *slow }));
            }
        }
        for (s, index, value) in speeds {
            h.call(s, Req::SetParam { index, value });
        }
        for r in chains {
            if let Some(Resp::Params { params }) = h.call(r, Req::Params { first: 0, count: (sounds::RACK_UNITS * sounds::RACK_PER_UNIT) as i32 }) {
                for p in params.iter().step_by(sounds::RACK_PER_UNIT).filter(|p| p.display == "Rotary") {
                    set_by_display(h, r, p.index + 1, want);
                }
            }
        }
        self.message = format!("Rotary {}", want.to_lowercase());
    }

    /// The sounds the current step plays, to change (the step they come from).
    fn cur_step_mut(&mut self) -> Option<&mut StepSounds> {
        let g = self.song()?.song_id.clone();
        let src = self.source()?;
        self.loaded.get_mut(&g)?.sounds.steps.get_mut(&src)
    }

    /// The current song's transpose, semitones.
    fn song_transpose(&self) -> i8 {
        self.song().and_then(|s| self.loaded.get(&s.song_id)).map_or(0, |l| l.sounds.transpose)
    }

    fn cur_layers(&self) -> Option<(&Vec<Layer>, &Vec<usize>)> {
        let song = self.song()?;
        let l = self.loaded.get(&song.song_id)?;
        let src = self.source()?;
        Some((&l.sounds.steps.get(&src)?.layers, l.slots.get(&src)?))
    }

    /// The slot the Sound page edits: the rack being edited, else the selected layer's.
    fn sel_slot(&self) -> Option<usize> {
        if let Some(i) = self.editing_fx {
            return self.fx_slot(i);
        }
        if self.editing_insert {
            return self.layer_slot().and_then(|s| self.inserts.get(&s)).map(|&(r, _)| r);
        }
        match self.editing_rack {
            Some(r) => self.rack_slot.get(r).copied(),
            // A shared send's board with no pedal picked: nothing (not the sound behind it).
            None if self.fx_bus.is_some() => None,
            None => self.layer_slot(),
        }
    }

    /// The selected layer's slot.
    fn layer_slot(&self) -> Option<usize> {
        self.cur_layers().and_then(|(_, s)| s.get(self.selected).copied())
    }

    /// Moves to `p`: songs loaded and let go around it, its step applied.
    pub fn go(&mut self, p: Position, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.load_picked(h, o); // a pick waiting lands where it was made
        let p = self.set.clamp_position(p);
        if p != self.pos {
            self.try_end(h, o); // the step trying borrowed is put back before leaving it
            self.scratch_end(h, o); // so is the scratch step's
        }
        let song_changed = p.song != self.pos.song;
        let cut = song_changed && p != self.pos && !self.gapless_between(self.pos.song, p.song);
        if p != self.pos {
            self.note_leaving(); // a rack that changes keeps those still ringing (`swap_rack`)
            self.moved_at = Some(Instant::now());
            self.scene_ii = false;
            self.scene_ringing = 0;
            self.solo.clear();
            self.browse = None;
            if self.screen == "play" {
                self.section = 0;
                self.page = 0;
                self.play_fx = false;
            }
        }
        self.pos = p;
        let keep = self.warm_songs(p);
        // The new step plays first. Writing the songs that leave (reading every sound back, an
        // fsync) and loading the next one wait until it does, so they never hold up a change
        // inside the warm songs. Only a jump to a song not held yet frees and loads first, so it
        // gets the slots and the memory.
        if song_changed {
            self.drop_locked_edits(p, h, o);
        }
        let here_held = self.set.song(p.song).is_none_or(|s| self.loaded.contains_key(&s.song_id));
        if cut {
            // Gapless off: the notes held end before the new sound plays, and before a song
            // jumped to loads, so it keeps off nothing they held (`free_device`, `let_go`).
            self.cut_held(o);
        }
        if !here_held {
            self.hold_around(p, &keep, h, o);
        }
        if here_held {
            // Held ahead with its first step only, and this is another step (a jump to it):
            // its sounds are placed now, so it plays.
            let g = self.set.song(p.song).map(|x| x.song_id.clone());
            if let (Some(g), Some(src)) = (g, self.source()) {
                if self.loaded.get(&g).is_some_and(|l| l.waiting.contains(&src)) {
                    self.complete_song(&g, h);
                }
            }
        }
        if !cut && (song_changed || p != self.pos) {
            self.dodge_held_devices(h); // rapid A -> B -> C while A is still held: keep A uncut
            self.cut_shared_held(o); // a device shared for want of memory: the same, for it alone
        }
        if song_changed {
            self.selected = 0;
        }
        self.apply(h, o);
        self.tell_song_level(o);
        self.remember_leaving();
        self.leaving.clear();
        if here_held {
            self.hold_around(p, &keep, h, o);
        }
        self.quiet_idle(o, Instant::now()); // what was just loaded ahead is not heard
        self.ready_ahead(h, Instant::now());
        self.ready_racks(h, Instant::now());
        self.rank_hosts(h);
    }

    /// Of the current step's slots in `mask`, those the keys play: a sound muted on this scene
    /// (or left out of a solo) gets no notes, so its plugin renders nothing. Seen 2026-12-15:
    /// muting a sound saved no CPU, its plugin played every note into a gain of 0. Its notes
    /// still held end where they started (`engine::keys::Router`); it stays loaded and heard
    /// as part of the step (`current_mask`), so unmuting is instant.
    fn keyed(&self, mask: u64) -> u64 {
        let (ii, soloing) = (self.on_ii(), self.soloing());
        let Some((ls, slots)) = self.cur_layers() else { return mask };
        ls.iter().zip(slots).filter(|(l, &s)| s < 64 && !l.is_midi_out() && (l.muted(ii) || (soloing && !self.solo.contains(&s)))).fold(mask, |m, (_, &s)| m & !(1 << s))
    }

    /// The current step's slots and their own chains.
    /// The slots after sound `s`: its own chain and its FX plugins.
    fn stages_mask(&self, s: usize) -> u64 {
        let mut m = self.inserts.get(&s).map_or(0, |&(r, _)| 1u64 << r);
        for x in self.fx_hosts.get(&s).into_iter().flatten().flatten() {
            m |= 1 << x.slot;
        }
        m
    }

    fn playing_mask(&self) -> u64 {
        let mut m = self.current_mask;
        for s in 0..SLOTS {
            if self.current_mask & (1 << s) != 0 {
                m |= self.stages_mask(s);
            }
        }
        for x in self.bus_hosts.iter().flatten().flatten().chain(self.bus_tails.iter().map(|(x, _)| x)) {
            m |= 1 << x.slot;
        }
        for t in &self.rack_tails {
            m |= 1 << t.slot;
        }
        m
    }

    /// Takes every sound the step does not play off the mix now, tails included (PANIC, ERASE).
    pub(super) fn quiet_left(&mut self, o: &mut dyn Out) {
        self.keys_held = 0; // the panic let every key go
        self.scene_ringing = 0;
        self.quiet_rack_tails(o);
        // Send tails too: silent now, stopped at the next `end_tails`.
        let at = Instant::now();
        for (x, until) in &mut self.bus_tails {
            o.render(ToRender::Gain { slot: x.slot as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: x.slot as u8, sends: [0.0; SENDS] });
            *until = at;
        }
        let far = Instant::now() + TIDY_QUIET;
        for s in 0..SLOTS {
            if self.playing_mask() & (1 << s) == 0 {
                self.heard_at.remove(&s);
            }
        }
        self.quiet_idle(o, far);
    }

    /// Mutes the sounds no step plays: those loaded ahead for the songs around, at once, and
    /// those the set moved away from once `TIDY_QUIET` has let their tails ring out. Every slot
    /// is in the mix at its last level, so a plugin that sounds without notes (a noise or LFO
    /// patch, a vocoder) was heard on songs that have no such sound. The racks stay: steps
    /// reach them through sends. Ours (2026-12-10, the player heard a noise sweep on Domino and
    /// Shallow; seen on the unit: about -75 dB out with nothing on the step). Called often.
    pub fn quiet_idle(&mut self, o: &mut dyn Out, now: Instant) {
        let keep = self.playing_mask();
        // A new sound no step routes yet takes no audio in (the step's own were routed; racks,
        // chains and FX plugins set theirs as they start).
        let unset = self.input_unset.take();
        // A rack's spare is no effect yet: silent, with no input, until it takes the rack's place.
        let spare = |s: usize| self.rack_spare.iter().flatten().any(|(x, _)| *x == s);
        let effect = |s: usize| (self.is_rack(s) && !spare(s)) || self.is_insert(s) || self.is_bus_host(s) || self.is_fx_host(s);
        for s in (0..SLOTS).filter(|&s| unset & (1 << s) != 0 && keep & (1 << s) == 0 && self.used[s] && !effect(s)) {
            self.note_input(s, None);
            o.render(ToRender::Input { slot: s as u8, bus: None });
            if spare(s) {
                o.render(ToRender::Gain { slot: s as u8, gain: 0.0 });
                o.render(ToRender::Sends { slot: s as u8, sends: [0.0; SENDS] });
            }
        }
        // Preloaded Own FX inserts (`preload_insert`): wire their bus and keep them silent until
        // their song plays.
        let pending_inserts: Vec<(usize, usize)> = self.inserts.values().copied().filter(|&(r, _)| unset & (1 << r) != 0 && keep & (1 << r) == 0 && self.used[r]).collect();
        for (r, bus) in pending_inserts {
            self.set_input(r, Some(bus as u8), o);
            o.render(ToRender::Gain { slot: r as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: r as u8, sends: [0.0; SENDS] });
            self.muted |= 1u64 << r;
        }
        // Idle devices/inserts queued by `ready_ahead` to be muted before `SetState` runs on them.
        let mut to_mute = self.pending_mute & !keep;
        self.pending_mute = 0;
        while to_mute != 0 {
            let s = to_mute.trailing_zeros() as usize;
            let bit = 1u64 << s;
            to_mute &= to_mute - 1;
            if !self.used[s] || self.muted & bit != 0 || self.keys_held & bit != 0 {
                continue;
            }
            o.render(ToRender::Gain { slot: s as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: s as u8, sends: [0.0; SENDS] });
            self.left_sends.remove(&s);
            self.muted |= bit;
        }
        // Layers muted by a Scene I/II switch while held or sounding: keep them unmuted until
        // their keys/pedal let go and their natural release tail falls silent, then mute them.
        let mut check_scene = self.scene_ringing;
        while check_scene != 0 {
            let s = check_scene.trailing_zeros() as usize;
            let bit = 1u64 << s;
            check_scene &= check_scene - 1;
            if self.current_mask & bit == 0 {
                self.scene_ringing &= !bit;
                continue;
            }
            if self.keys_held & bit != 0 {
                self.heard_at.insert(s, now);
                continue;
            }
            if self.sounding(s, now) || self.heard_at.get(&s).is_some_and(|t| now.saturating_duration_since(*t) < Duration::from_millis(500)) {
                continue;
            }
            self.scene_ringing &= !bit;
            if let Some((ls, slots)) = self.cur_layers() {
                if let Some((layer, _)) = ls.iter().zip(slots).find(|(_, &x)| x == s) {
                    self.route(s, layer, o);
                }
            }
        }
        // A sound's own chain and FX plugins come after it: they stay while it rings (seen
        // 16 Dec 2026: held notes over a change stopped when their chain was muted).
        let ringing = |s: usize| self.keys_held & 1 << s != 0 || self.heard_at.get(&s).is_some_and(|t| now.saturating_duration_since(*t) < TIDY_QUIET);
        let mut after = 0u64;
        for s in (0..SLOTS).filter(|&s| ringing(s)) {
            after |= self.stages_mask(s);
        }
        for s in 0..SLOTS {
            let bit = 1u64 << s;
            if keep & bit != 0 || self.muted & bit != 0 || !self.used[s] || self.is_rack(s) || self.is_bus_host(s) {
                continue;
            }
            if after & bit != 0 {
                continue;
            }
            if self.keys_held & bit != 0 {
                // Held over a song change: it rings for as long as it is held, then its tail.
                self.heard_at.insert(s, now);
                continue;
            }
            if self.heard_at.get(&s).is_some_and(|t| now.saturating_duration_since(*t) < TIDY_QUIET) {
                continue;
            }
            o.render(ToRender::Gain { slot: s as u8, gain: 0.0 });
            o.render(ToRender::Sends { slot: s as u8, sends: [0.0; SENDS] });
            self.left_sends.remove(&s);
            self.muted |= bit;
        }
    }

    /// Holds song `song` ready. `first_only`: only its first step's sounds now (the song next
    /// to the one playing needs no more at the change), the rest once it plays (`complete_song`).
    fn load_song(&mut self, song: &Song, h: &mut dyn Hosts, first_only: bool) {
        self.gapless_shared.remove(&song.song_id); // found again as it loads
        let kept = self.unsaved.remove(&song.song_id);
        let edited = kept.is_some();
        let sounds = match kept.map(Ok).unwrap_or_else(|| sounds::load(&self.paths.sounds, &song.song_id, &song.title)) {
            Ok(s) => {
                if !edited {
                    self.unreadable.remove(&song.song_id); // only a file that read: kept edits say nothing of it
                }
                s
            }
            Err(e) => {
                self.message = e;
                self.unreadable.insert(song.song_id.clone());
                SongSounds::new(&song.song_id, &song.title)
            }
        };
        let mut sounds = sounds;
        let seeded = self.seed_extra(song, &mut sounds);
        let edited = edited || seeded;
        let seq = Self::sequence(song);
        let first = if first_only { sounds.source_step(&seq, 0).map(str::to_string) } else { None };
        let mut slots = HashMap::new();
        let mut waiting = Vec::new();
        self.loading_song = Some(song.song_id.clone());
        // Order distinct steps by the song's sequence so adjacent steps within a multi-step song
        // (e.g. Intro -> Drop -> Chorus) take alternating devices instead of colliding on one.
        let mut ordered: Vec<String> = Vec::new();
        for s in &seq {
            if sounds.steps.contains_key(s) && !ordered.contains(s) {
                ordered.push(s.clone());
            }
        }
        for k in sounds.steps.keys() {
            if !ordered.contains(k) {
                ordered.push(k.clone());
            }
        }
        let multi = ordered.len() > 1;
        let mut prev_devices: HashSet<u8> = HashSet::new();
        for (idx, step) in ordered.iter().enumerate() {
            let Some(st) = sounds.steps.get_mut(step) else { continue };
            if first_only && first.as_deref() != Some(step.as_str()) {
                // Placed once the song plays (`complete_song`): no host, no device yet.
                for l in st.layers.iter_mut() {
                    l.device = None;
                }
                slots.insert(step.clone(), vec![NO_SLOT; st.layers.len()]);
                waiting.push(step.clone());
                continue;
            }
            let avoid = if multi {
                let mut a = prev_devices.clone();
                if idx == 0 {
                    a.extend(self.neighbour_song_devices(&song.song_id, -1));
                }
                if idx + 1 == ordered.len() {
                    a.extend(self.neighbour_song_devices(&song.song_id, 1));
                }
                a
            } else {
                self.neighbour_devices(&song.song_id)
            };
            let v = self.place_step(&song.song_id, &mut st.layers, &avoid, h);
            prev_devices = st.layers.iter().filter_map(|l| l.device).collect();
            slots.insert(step.clone(), v);
        }
        self.loading_song = None;
        self.loaded.insert(song.song_id.clone(), Loaded { sounds, slots, edited, waiting });
        self.claimed.clear();
    }

    /// Places the layers of one step of song `g`: each device layer takes a device of its kind
    /// the step does not use yet (keeping off `avoid`), each other layer a slot (shared or
    /// started). The step's slots.
    fn place_step(&mut self, g: &str, layers: &mut [Layer], avoid: &HashSet<u8>, h: &mut dyn Hosts) -> Vec<usize> {
        for i in 0..layers.len() {
            let plugin = layers[i].plugin.clone();
            if self.devtab.kind(&plugin).is_some() {
                let taken: Vec<Layer> = layers[..i].to_vec();
                let state = layers[i].state.clone();
                layers[i].device = match self.free_device_avoiding(&plugin, &state, &taken, avoid, g, h) {
                    Ok(d) => {
                        self.claimed.extend(d.map(usize::from));
                        d
                    }
                    Err(e) => {
                        self.refused = true;
                        if !self.protect_next {
                            self.message = e;
                        }
                        None
                    }
                };
            }
        }
        let mut v: Vec<usize> = Vec::with_capacity(layers.len());
        for l in layers.iter() {
            let s = self.instantiate(l, &v, h).unwrap_or(NO_SLOT);
            v.push(s);
        }
        v
    }

    /// Places the steps of song `g` that `load_song` left waiting (it was loaded ahead with its
    /// first step only): the step playing first, then the others in the song's order.
    fn complete_song(&mut self, g: &str, h: &mut dyn Hosts) {
        let Some(l) = self.loaded.get_mut(g) else { return };
        if l.waiting.is_empty() {
            return;
        }
        let mut waiting = std::mem::take(&mut l.waiting);
        let ordered: Vec<String> = self
            .set
            .songs()
            .find(|s| s.song_id == g)
            .map(|song| {
                let mut v = Vec::new();
                for s in Self::sequence(song) {
                    if !v.contains(&s) {
                        v.push(s);
                    }
                }
                v
            })
            .unwrap_or_default();
        if let Some(song) = self.set.songs().find(|s| s.song_id == g).cloned() {
            let seq = Self::sequence(&song);
            let here = if self.song().is_some_and(|s| s.song_id == g) { self.pos.step } else { 0 };
            let order = |st: &String| seq.iter().position(|x| x == st).map_or(usize::MAX, |i| (i + seq.len() - here.min(seq.len())) % seq.len().max(1));
            waiting.sort_by_key(order);
        }
        self.loading_song = Some(g.to_string());
        for step in waiting {
            let Some(mut layers) = self.loaded.get(g).and_then(|l| l.sounds.steps.get(&step)).map(|st| st.layers.clone()) else { continue };
            let avoid = self.step_avoid_devices(g, &step, &ordered);
            let v = self.place_step(g, &mut layers, &avoid, h);
            if let Some(l) = self.loaded.get_mut(g) {
                if let Some(st) = l.sounds.steps.get_mut(&step) {
                    for (own, new) in st.layers.iter_mut().zip(&layers) {
                        own.device = new.device;
                    }
                }
                l.slots.insert(step, v);
            }
        }
        self.loading_song = None;
        self.claimed.clear();
    }

    /// A song added during the gig (a Jam, a song from the library played next) that has no
    /// sounds of its own yet starts with the sounds of the step playing, so the player plays on
    /// without a gap to fill. Its other steps follow its first, as in any song. True when it did.
    /// Ours (2026-12-11).
    fn seed_extra(&self, song: &Song, sounds: &mut SongSounds) -> bool {
        if !song.is_extra() || !sounds.steps.is_empty() || sounds::path(&self.paths.sounds, &song.song_id).exists() {
            return false;
        }
        if self.song().is_none_or(|s| s.song_id == song.song_id) {
            return false;
        }
        let Some((st, _)) = self.cur_step() else { return false };
        let Some(first) = Self::sequence(song).into_iter().next() else { return false };
        sounds.steps.insert(first, st.clone());
        true
    }

    /// Gives the layer a free slot and starts its plugin there.
    /// `taken`: the slots the step's other sounds play on. A running sound is shared only with
    /// other steps and songs, never twice on one step: each slot has one zone, level and sends,
    /// so two Pianos split over the keys need two instances.
    fn instantiate(&mut self, l: &Layer, taken: &[usize], h: &mut dyn Hosts) -> Option<usize> {
        if l.is_midi_out() {
            return Some(NO_SLOT); // no plugin: it plays through an out slot (`apply_midi`)
        }
        if let Some(d) = l.device.map(|d| d as usize).filter(|&d| d < self.devices.len() && self.devices[d] == l.plugin) {
            return Some(self.device_slot[d]); // its sound is recalled on the device when its step plays
        }
        if let Some((&s, _)) = self.shapes.iter().find(|(s, (p, st))| *p == l.plugin && *st == l.state && !taken.contains(s)) {
            return Some(s); // the same sound runs already: share it (Ours, for a large plugin's memory)
        }
        self.start_slot(l, h)
    }

    /// Starts the layer's plugin on a slot of its own.
    fn start_slot(&mut self, l: &Layer, h: &mut dyn Hosts) -> Option<usize> {
        let Some(s) = self.slot_for_sound(h) else {
            self.message = format!("No free slot for {}: too many sounds held ready", l.name);
            return None;
        };
        if !self.free_memory(self.need_mb(&l.plugin, h) + FLOOR_MB, h) {
            self.refused = true;
            if !self.protect_next {
                self.message = format!("Not enough memory for {}: {} MB free", l.name, h.mem_free_mb().unwrap_or(0));
            }
            return None;
        }
        self.used[s] = true;
        self.rss_base.remove(&s);
        self.names.remove(&s);
        self.shapes.insert(s, (l.plugin.clone(), l.state.clone()));
        self.enqueue(s, &l.plugin, &l.state, h);
        Some(s)
    }

    /// The selected layer's slot, made its own before an edit to its sound: a slot other layers
    /// share is copied first (the copy starts with the same sound). None when there is nothing
    /// to edit yet: no layer, or its own copy is still loading.
    fn edit_slot(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) -> Option<usize> {
        self.load_picked(h, o); // a knob turned before browsing rests edits the preset shown
        if self.editing_insert || self.editing_fx.is_some() {
            return self.sel_slot();
        }
        if let Some(r) = self.editing_rack {
            return self.rack_slot.get(r).copied();
        }
        if self.fx_bus.is_some() {
            return None;
        }
        let s = self.layer_slot()?;
        if self.queued(s) {
            // Its host has not started yet: an edit now would not reach it.
            self.message = format!("{}: waiting to load, a moment", self.cur_layers()?.0.get(self.selected)?.name);
            self.changed = true;
            return None;
        }
        if self.is_device(s) {
            self.device_dirty.insert(s);
            return Some(s);
        }
        let known = self.shapes.remove(&s); // about to change
        if self.refs(s) <= 1 {
            return Some(s);
        }
        let mut layer = self.cur_layers()?.0.get(self.selected)?.clone();
        if known.as_ref().is_some_and(|(p, st)| *p == layer.plugin && *st == layer.state) {
            // Plays the layer's sound as given: not asked, as a plugin still loading may answer
            // with another (`capture`).
        } else if let Some(Resp::State { state }) = h.call(s, Req::GetState) {
            layer.state = state;
        }
        let shape = (layer.plugin.clone(), layer.state.clone());
        self.shapes.insert(s, shape); // unchanged after all, for the others
        let own = self.start_slot(&layer, h)?;
        let (g, src, sel) = (self.song()?.song_id.clone(), self.source()?, self.selected);
        if let Some(v) = self.loaded.get_mut(&g).and_then(|l| l.slots.get_mut(&src)) {
            v[sel] = own;
        }
        self.edited();
        let page = (self.section, self.page);
        self.apply(h, o); // plays the copy now
        (self.section, self.page) = page;
        if h.status(own) == SlotStatus::Ok {
            self.shapes.remove(&own); // about to change
            Some(own)
        } else {
            // Holds the copied sound until an edit lands (then the next `edit_slot` clears it), so a
            // save meanwhile writes that, not what the copy answers while it loads.
            self.message = format!("{}: this step gets its own copy, a moment", layer.name);
            None
        }
    }

    /// Tells the render thread what the current step plays.
    fn apply(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        let before: Vec<Option<f32>> = self.perform.iter().map(|k| (!k.name.is_empty()).then_some(k.value)).collect();
        let before_song = self.perform_song;
        let mut mask = 0u64;
        let mut line_direct = true;
        if let (Some(song), Some(src)) = (self.song().cloned(), self.source()) {
            if let Some(l) = self.loaded.get(&song.song_id) {
                if let (Some(st), Some(slots)) = (l.sounds.steps.get(&src), l.slots.get(&src)) {
                    let hand: Vec<(usize, PluginState)> =
                        st.layers.iter().zip(slots).filter(|(_, &s)| self.is_device(s)).map(|(l, &s)| (s, l.state.clone())).collect();
                    for (s, state) in hand {
                        self.hand_device(s, (song.song_id.clone(), src.clone()), &state, h);
                    }
                    let l = &self.loaded[&song.song_id];
                    let (st, slots) = (&l.sounds.steps[&src], &l.slots[&src]);
                    let playing: Vec<(Layer, usize)> = st.layers.iter().cloned().zip(slots.iter().copied()).collect();
                    line_direct = !playing.iter().any(|(l, _)| self.audio_bus(l) == Some(engine::LINE_IN_BUS as u8));
                    for (layer, s) in playing.iter().filter(|(l, s)| *s != NO_SLOT && !l.is_midi_out()) {
                        if let Some(state) = &layer.insert {
                            self.give_insert(*s, state, h, o);
                        }
                        if !layer.fx_plugins.is_empty() {
                            self.give_fx_plugins(*s, &layer.fx_plugins, h, o);
                        }
                        self.route(*s, layer, o);
                        mask |= 1 << s;
                        o.render(ToRender::Zone { slot: *s as u8, zone: self.zone_of(layer) });
                        o.render(ToRender::Arp { slot: *s as u8, arp: layer.arp.as_ref().map(|a| a.settings()) });
                    }
                }
            }
        }
        let out_mask = self.apply_midi(o);
        // Set up racks, rack/FX tail swaps, bus plugins and morphs BEFORE switching Current, so
        // the very first notes of the new step never hit the old racks, FX or morph positions.
        self.give_racks(h, o);
        self.give_bus_plugins(h, o);
        o.render(ToRender::UsbStrips(self.usb_strips())); // after the racks: one may have swapped
        // A step's sounds start from where the wheel, the pedal and its Q-Links are now.
        self.apply_morphs_of(true, h);
        self.swap_fx(o); // the reverb and delay of the step left ring out with what still holds
        self.render_fx(o);
        o.render(ToRender::Current(self.keyed(mask) | out_mask));
        self.tell_tempo(h);
        self.tell_clock(o);
        o.footswitch_reversed(self.footswitch_reversed);
        self.tell_parts(o);
        let now = Instant::now();
        for s in 0..SLOTS {
            if (self.current_mask | mask) & (1 << s) != 0 {
                let t = self.heard_at.entry(s).or_insert(now); // a slot leaving the step counts from now
                *t = (*t).max(now);
            }
        }
        self.current_mask = mask;
        self.tell_together(h);
        let playing_now = self.playing_mask();
        self.muted &= !playing_now; // `route` gave them their level again
        self.pending_mute &= !playing_now;
        self.device_ready_at.retain(|&s, _| playing_now & (1u64 << s) == 0);
        o.render(ToRender::LineDirect(line_direct));
        let n = self.cur_layers().map_or(0, |(l, _)| l.len());
        if self.selected >= n {
            self.selected = n.saturating_sub(1);
        }
        self.presets.clear();
        self.refresh(h);
        self.refresh_perform(h);
        if before_song == Some(self.pos.song) {
            self.keep_values(&before, h);
        }
        self.pad_lights(o);
        self.refresh_pads(false, o);
        self.changed = true;
    }

    /// Q-Links with Keep value start where the step before left the same Q-Link.
    fn keep_values(&mut self, before: &[Option<f32>], h: &mut dyn Hosts) {
        let sets: Vec<(usize, i32, f32)> = match self.cur_step() {
            Some((st, slots)) => (0..PERFORM_KNOBS)
                .filter_map(|k| Some((st.perform_knob(k).filter(|p| p.keep)?, (*before.get(k)?)?)))
                .flat_map(|(p, v)| p.targets().into_iter().filter_map(|t| slots.get(t.layer).map(|&s| (s, t.param, v))).collect::<Vec<_>>())
                .collect(),
            None => return,
        };
        if sets.is_empty() {
            return;
        }
        for (s, param, v) in sets {
            if h.status(s) == SlotStatus::Ok {
                h.call(s, Req::SetParam { index: param, value: v });
                self.shapes.remove(&s);
            }
        }
        self.refresh_perform(h);
    }

    /// Reads the selected layer's program, its sections and its page of parameters from its host.
    fn refresh(&mut self, h: &mut dyn Hosts) {
        self.knobs.clear();
        self.refresh_morph_views(h);
        if self.play_fx && self.screen == "play" {
            self.knobs = self.play_fx_knobs();
            return;
        }
        let Some(s) = self.sel_slot() else {
            self.pages = 0;
            self.sections.clear();
            self.sections_for = None;
            self.quick_on = false;
            self.preset.clear();
            return;
        };
        if h.status(s) != SlotStatus::Ok {
            self.pages = 0;
            self.preset = "loading…".into();
            return;
        }
        let Some(Resp::Info { num_params, program, program_name, .. }) = h.call(s, Req::Info) else { return };
        self.program = program;
        self.names.insert(s, program_name.clone());
        self.preset = program_name;
        if self.sections_for != Some(s) {
            let params: Vec<(String, f32)> = match h.call(s, Req::Params { first: 0, count: num_params.max(0) }) {
                Some(Resp::Params { params }) => params.into_iter().map(|p| (p.name, p.value)).collect(),
                _ => return,
            };
            let names: Vec<String> = params.iter().map(|(n, _)| n.clone()).collect();
            self.sections = if fxunits::is_rack(&names) { fxunits::sections(&names) } else { rparams::sections(&names) };
            // A device shows its one layer only.
            let kind = self.device_slot.iter().position(|&x| x == s).and_then(|d| self.devtab.kind(&self.devices[d]));
            if let Some(kind) = kind {
                self.sections = rparams::device_sections(kind, std::mem::take(&mut self.sections), &params);
            }
            self.sections_for = Some(s);
            self.quick_on = false;
            self.sync_quick();
            self.section = 0;
            self.page = 0;
        }
        self.sync_quick();
        self.chain_types.clear();
        if self.editing_rack.is_some() || self.editing_insert {
            if let Some(Resp::Params { params }) = h.call(s, Req::Params { first: 0, count: (fxunits::UNITS * fxunits::PER_UNIT) as i32 }) {
                let values: Vec<f32> = params.iter().map(|p| p.value).collect();
                if values.len() == fxunits::UNITS * fxunits::PER_UNIT {
                    self.chain_types = fxunits::unit_types(&values);
                    self.unit_kinds.insert(s, self.chain_types.clone());
                }
            }
        }
        if self.screen == "play" {
            self.play_hero(s, h);
        }
        if self.s4.is_some() && self.refresh_s4(s, h) {
            return;
        }
        if self.panel.is_some() && self.refresh_panel(s, h) {
            return;
        }
        if self.on_quick() {
            self.pages = 1;
            self.page = 0;
            let quick: Vec<Option<i32>> = (0..PERFORM_KNOBS).map(|k| self.sel_layer().and_then(|l| l.quick_param(k))).collect();
            self.knobs = quick
                .into_iter()
                .map(|p| {
                    let got = p.and_then(|p| match h.call(s, Req::Params { first: p, count: 1 }) {
                        Some(Resp::Params { params }) => params.into_iter().next(),
                        _ => None,
                    });
                    got.map_or_else(KnobView::default, |p| KnobView { display: show(&p.display, &p.label), name: p.name, value: p.value, keep: false, source: String::new() })
                })
                .collect();
            return;
        }
        let Some(sec) = self.sections.get(self.section.min(self.sections.len().saturating_sub(1))).cloned() else {
            self.pages = 0;
            return;
        };
        self.section = self.section.min(self.sections.len() - 1);
        self.pages = sec.pages();
        self.page = self.page.min(self.pages - 1);
        let first = sec.start + self.page * 4;
        let count = (sec.end - first).min(4);
        if let Some(Resp::Params { params }) = h.call(s, Req::Params { first: first as i32, count: count as i32 }) {
            self.knobs = params.into_iter().map(|p| KnobView { display: show(&p.display, &p.label), name: short_param(&p.name, &sec.name), value: p.value, keep: false, source: String::new() }).collect();
        }
    }

    /// The plugin the Sound page edits now: the selected sound's, or a rack's.
    fn sel_plugin(&self) -> Option<String> {
        if let Some(i) = self.editing_fx {
            return self.board_plugins().get(i).map(|p| p.plugin.clone());
        }
        if self.editing_rack.is_some() || self.editing_insert {
            return self.devtab.rack_name().map(str::to_string);
        }
        self.sel_layer().map(|l| l.plugin.clone())
    }

    /// The selected sound, not a rack or its own chain.
    fn sel_layer(&self) -> Option<&Layer> {
        self.cur_layers()?.0.get(self.selected)
    }

    fn edited(&mut self) {
        match std::mem::take(&mut self.mark) {
            Mark::Selected => self.mark_changed(Some(self.selected)),
            Mark::Step => self.mark_changed(None),
            Mark::Nothing => {}
        }
        let devs: Vec<usize> = self.cur_layers().map(|(_, s)| s.iter().copied().filter(|&s| self.is_device(s)).collect()).unwrap_or_default();
        self.device_dirty.extend(devs);
        if let Some(k) = self.heavy_key() {
            self.heavy.forget(&k); // measured again as it is now
        }
        if let Some(g) = self.song().map(|s| s.song_id.clone()) {
            if let Some(l) = self.loaded.get_mut(&g) {
                l.edited = true;
            }
        }
        self.dirty_since = Some(Instant::now());
        self.changed = true;
    }

    /// The step whose sounds play here, and its sound `layer`, changed since their presets.
    fn mark_changed(&mut self, layer: Option<usize>) {
        let Some(st) = self.cur_step_mut() else { return };
        if let Some(r) = st.preset.as_mut() {
            r.changed = true;
        }
        if let Some(r) = layer.and_then(|i| st.layers.get_mut(i)).and_then(|l| l.preset.as_mut()) {
            r.changed = true;
        }
    }

    /// The sound playing on slot `s` here changed since its preset (and so the step).
    fn mark_slot(&mut self, s: usize) {
        let i = self.cur_step().and_then(|(_, slots)| slots.iter().position(|&x| x == s));
        self.mark_changed(i);
    }

    /// Every ~10 ms: writes edits that have rested long enough.
    pub fn tick(&mut self, h: &mut dyn Hosts, now: Instant) {
        self.pump(h);
        self.ready_ahead(h, now);
        self.ready_racks(h, now);
        if self.power.tick(now) == crate::power::Step::Closed {
            self.changed = true;
        }
        let left = self.power.left_s(now);
        if left != self.power_left {
            self.power_left = left; // the countdown on the prompt
            self.changed = true;
        }
        let due = self.mem_checked.is_none_or(|t| now.duration_since(t) >= Duration::from_millis(500));
        if due {
            self.mem_checked = Some(now);
            let mb = h.mem_free_mb();
            if mb.map(|m| m / 50) != self.mem_free.map(|m| m / 50) {
                self.changed = true; // shown in 50 MB steps
            }
            self.mem_free = mb;
            // A host that restarted (a crash, a lean restart) starts at 120 BPM again.
            for sl in 0..self.used.len() {
                if self.used[sl] && h.status(sl) != SlotStatus::Ok {
                    self.tempo_told.remove(&sl);
                }
            }
            self.tell_tempo(h);
        }
        self.apply_morphs(h);
        if due && h.mem_free_mb().is_some_and(|mb| mb < LOW_MB) {
            self.went_short = false;
            self.free_memory(LOW_MB, h);
            if std::mem::take(&mut self.went_short) {
                self.note_short(now);
                self.message = memory::LOW_MESSAGE.into();
                self.changed = true;
            }
        }
        if self.tidy_checked.is_none_or(|t| now.duration_since(t) >= TIDY_EVERY) {
            self.tidy_checked = Some(now);
            self.learn_costs(h);
            self.tidy(h, now);
        }
        if self.dirty_since.is_some_and(|t| now.duration_since(t) >= AUTOSAVE_AFTER + self.save_wait) {
            // Every held song with edits, not only the current one: an edit made just before
            // moving on would otherwise wait until its song is let go, and a crash would lose it.
            // Not after a caught fault (`fault`), until the player has saved by hand.
            let auto = self.save_mode == SaveMode::Auto && !self.faulted;
            let mut failed = false;
            if auto {
                let edited: Vec<String> = self.loaded.iter().filter(|(_, l)| l.edited).map(|(g, _)| g.clone()).collect();
                for g in edited {
                    failed |= !self.save_song(&g, h);
                }
                failed |= !self.write_kept(); // songs let go whose write failed then
            }
            if self.rack_dirty && auto {
                self.save_racks(h);
            }
            if failed {
                // Tried again by itself, waiting longer each time it fails.
                self.dirty_since = Some(now);
                self.save_wait = (self.save_wait * 2).clamp(SAVE_WAIT_FIRST, SAVE_WAIT_MAX);
            } else {
                self.dirty_since = None;
                self.save_wait = Duration::ZERO;
            }
            self.changed = true;
        }
    }

    /// The power button went down at `now` (`Cmd::PowerKey` is this at the time it arrives).
    pub fn power_key(&mut self, now: Instant, h: &mut dyn Hosts, o: &mut dyn Out) {
        let step = self.power.key(now);
        self.power_step(step, h, o);
    }

    /// What the power prompt's answer asks for. Powering off: the unsaved songs saved first (or
    /// dropped, as chosen), then lived told to stop with `EXIT_POWER_OFF`; its clean stop writes
    /// the rest (autosaved songs, the set position), as on any stop.
    fn power_step(&mut self, step: crate::power::Step, h: &mut dyn Hosts, o: &mut dyn Out) {
        use crate::power::Step;
        match step {
            Step::Nothing => {}
            Step::Opened | Step::Closed => self.changed = true,
            Step::PowerOff { save } => {
                if save && (self.save_mode == SaveMode::Manual || !self.unsaved_titles().is_empty()) {
                    self.save_now(h);
                } else if !save {
                    // Dropped: nothing kept for a later Save, and the stop writes nothing of
                    // them (without autosave it only captures the plugins' sounds).
                    self.unsaved.clear();
                }
                eprintln!("lived: power off ({})", if save { "saved" } else { "unsaved edits dropped" });
                self.message = "Powering off".into();
                self.changed = true;
                o.render(ToRender::Exit(crate::power::EXIT_POWER_OFF));
            }
        }
    }

    fn select(&mut self, layer: usize, h: &mut dyn Hosts, o: &mut dyn Out) {
        let n = self.cur_layers().map_or(0, |(l, _)| l.len());
        // From a shared send's board, back to the sounds even when the step has none.
        if layer < n || self.fx_bus.is_some() {
            self.editing_rack = None;
            self.editing_insert = false;
            self.editing_fx = None;
            self.fx_bus = None;
            self.selected = layer.min(n.saturating_sub(1));
            self.page = 0;
            self.presets.clear();
            self.refresh(h);
            self.pad_lights(o);
        }
    }

    /// The step id new sounds go to: the step playing now if it has its own, else the step whose
    /// sounds it plays, else (nothing in the song yet) this step.
    fn target_step(&self) -> Option<String> {
        self.source().or_else(|| self.step_id())
    }

    fn own_step_mut(&mut self) -> Option<&mut StepSounds> {
        let g = self.song()?.song_id.clone();
        let src = self.target_step()?;
        let l = self.loaded.get_mut(&g)?;
        l.slots.entry(src.clone()).or_default();
        Some(l.sounds.steps.entry(src).or_default())
    }

    /// The step whose sounds play now, with the slot of each layer.
    fn cur_step(&self) -> Option<(&StepSounds, &Vec<usize>)> {
        let song = self.song()?;
        let l = self.loaded.get(&song.song_id)?;
        let src = self.source()?;
        Some((l.sounds.steps.get(&src)?, l.slots.get(&src)?))
    }

    /// Hosts that finished loading since the last look: their page of parameters can be read.
    pub fn poll_hosts(&mut self, h: &mut dyn Hosts) {
        self.poll_hosts_at(h, Instant::now());
    }

    /// `poll_hosts` at `now`.
    pub fn poll_hosts_at(&mut self, h: &mut dyn Hosts, now: Instant) {
        let ready: Vec<usize> = self.pending_state.keys().copied().filter(|&s| h.status(s) == SlotStatus::Ok).collect();
        for s in ready {
            let state = self.pending_state.remove(&s).expect("listed above");
            if let Some(r) = self.rack_slot.iter().position(|&x| x == s) {
                // One try: a rack host that is up and refuses its units waits for the next move.
                if self.rack_given.get(r) != Some(&state) && self.hand_rack(r, s, state, h) {
                    self.read_rack_names(h);
                    self.changed = true;
                }
                continue;
            }
            if !self.is_device(s) {
                continue;
            }
            if matches!(h.call(s, Req::SetState { state: state.clone() }), Some(Resp::Ok)) {
                self.names.remove(&s);
                if self.sections_for == Some(s) {
                    self.sections_for = None;
                }
                if self.sel_slot() == Some(s) {
                    self.knobs.clear(); // read again below
                }
                self.changed = true;
            } else {
                self.pending_state.insert(s, state);
            }
        }
        if let Some(s) = self.loading_msg {
            if h.status(s) != SlotStatus::Loading && !self.queued(s) {
                // In (or gone): the message has said what it had to. Another message since stays.
                if self.message.ends_with(" loading") {
                    self.message.clear();
                    self.changed = true;
                }
                self.loading_msg = None;
            }
        }
        let blank = self.cur_step().is_some_and(|(st, _)| (0..PERFORM_KNOBS).any(|k| st.perform_knob(k).is_some() && self.perform[k].display.is_empty()));
        if blank {
            self.refresh_perform(h);
            self.changed = true;
        }
        let unnamed: Vec<usize> = self.cur_layers().map(|(_, slots)| slots.iter().copied().filter(|s| !self.names.contains_key(s)).collect()).unwrap_or_default();
        for s in unnamed {
            if h.status(s) == SlotStatus::Ok {
                if let Some(Resp::Info { program_name, .. }) = h.call(s, Req::Info) {
                    self.names.insert(s, program_name);
                    self.changed = true;
                }
            }
        }
        // A sound's own chain started by a step: what its units are, once its host runs.
        let unread: Vec<usize> = self
            .cur_layers()
            .map(|(_, slots)| slots.iter().filter_map(|s| self.inserts.get(s)).map(|&(r, _)| r).filter(|r| !self.unit_kinds.contains_key(r)).collect())
            .unwrap_or_default();
        for r in unread {
            if h.status(r) == SlotStatus::Ok {
                self.read_insert_name(r, h);
                self.check_insert(r, h, now);
                self.changed = true;
            }
        }
        if !self.racks_read && !self.rack_slot.is_empty() && self.rack_slot.iter().all(|&s| h.status(s) == SlotStatus::Ok) {
            self.read_rack_names(h);
            self.racks_read = true;
            self.changed = true;
        }
        if self.knobs.is_empty() {
            if let Some(s) = self.sel_slot() {
                if h.status(s) == SlotStatus::Ok {
                    self.refresh(h);
                    self.changed = true;
                }
            }
        }
    }
}

fn step_name(song: &Song, id: &str) -> String {
    song.step(id).and_then(|s| s.name.clone()).unwrap_or_else(|| "another step".into())
}

/// A parameter's value with its unit, once ("+0.0 dB" stays as it is).
/// Parameter `param` of slot `s` now.
fn param_value(h: &mut dyn Hosts, s: usize, param: i32) -> Option<f32> {
    match h.call(s, Req::Params { first: param, count: 1 }) {
        Some(Resp::Params { params }) => params.first().map(|p| p.value),
        _ => None,
    }
}

fn show(display: &str, label: &str) -> String {
    let (d, l) = (display.trim(), label.trim());
    if l.is_empty() || d.ends_with(l) {
        d.to_string()
    } else {
        format!("{d} {l}")
    }
}

/// "Organ A Volume" in section "Organ A" is "Volume" on the knob.
fn short_param(name: &str, section: &str) -> String {
    match name.strip_prefix(section) {
        Some(rest) if !rest.trim().is_empty() && !section.ends_with('…') => rest.trim().to_string(),
        _ => name.to_string(),
    }
}

/// A section's pad colour, by what it is: organs red, pianos amber, synths cyan, effects violet,
/// rotary and the rest by a steady hash, so a plugin's pads always look the same.
pub fn section_colour(name: &str) -> [u8; 3] {
    let n = name.to_lowercase();
    if n.starts_with("organ") || n.starts_with("rotary") {
        [127, 20, 0]
    } else if n.starts_with("piano") || n.starts_with("ep") {
        [127, 70, 0]
    } else if n.starts_with("synth") || n.starts_with("osc") || n.starts_with("filter") {
        [0, 90, 127]
    } else if name.ends_with('…') {
        [100, 100, 100]
    } else if name.len() <= 3 || n.contains("fx") || n.contains("delay") || n.contains("reverb") {
        [80, 0, 127]
    } else {
        const P: [[u8; 3]; 5] = [[0, 127, 60], [127, 0, 70], [90, 127, 0], [0, 127, 127], [127, 40, 40]];
        P[name.bytes().fold(0usize, |a, b| a.wrapping_mul(31).wrapping_add(b as usize)) % P.len()]
    }
}

/// "CC 20 · ch 1", "Note C3 · ch 2", "Program 4 · ch 1".
pub fn msg_name(m: [u8; 2]) -> String {
    let ch = (m[0] & 0x0F) + 1;
    match m[0] & 0xF0 {
        0x90 | 0x80 => format!("Note {} · ch {ch}", note_name(m[1])),
        0xC0 => format!("Program {} · ch {ch}", m[1] + 1),
        _ => format!("CC {} · ch {ch}", m[1]),
    }
}

/// A step's pad colour by its kind, the same in every song and on the screen.
pub fn step_colour(name: &str) -> [u8; 3] {
    rig::kind::StepKind::of(name).pad_rgb()
}

pub fn db_to_gain(db: f32) -> f32 {
    10f32.powf(db / 20.0)
}

/// "C3" for 48, as the MPC names the keybed (C3 = 48).
pub fn note_name(n: u8) -> String {
    const NAMES: [&str; 12] = ["C", "C#", "D", "D#", "E", "F", "F#", "G", "G#", "A", "A#", "B"];
    format!("{}{}", NAMES[n as usize % 12], n as i32 / 12 - 1)
}


/// The instruments to offer (`DeviceTable::offer`), by their short names.
fn offer(t: &DeviceTable, folders: Vec<String>) -> Vec<String> {
    let mut out = t.offer(folders);
    out.sort_by_key(|n| sounds::short_name(n).to_lowercase());
    out
}

/// Those of `plugins` that take the line in (`sounds::takes_line_in`).
fn line_in_plugins(dir: &Path, plugins: &[String]) -> Vec<String> {
    plugins.iter().filter(|p| sounds::takes_line_in(dir, p)).cloned().collect()
}

/// The instrument plugins under the plugins folder, by folder name, sorted (`plugin_folders`).
pub fn list_plugins(dir: &Path) -> Vec<String> {
    plugin_folders(dir).into_iter().filter(|n| !sounds::is_effect(dir, n)).collect()
}

/// The effect plugins under the plugins folder (`sounds::is_effect`), by folder name, sorted:
/// what a sound's FX plugins and a rack can be. They are never offered as instruments.
pub fn list_effects(dir: &Path) -> Vec<String> {
    plugin_folders(dir).into_iter().filter(|n| sounds::is_effect(dir, n)).collect()
}

/// The effect plugins a player can pick: those of `list_effects` that are not the FX rack
/// plugin or hidden by the device table.
fn effects_of(devtab: &DeviceTable, dir: &Path) -> Vec<String> {
    let all = list_effects(dir);
    let offered = devtab.offer(all.clone());
    all.into_iter().filter(|f| offered.contains(f)).collect()
}

/// Every plugin folder with a library, sorted by short name, without OpenMPC's manager, our own
/// Live OS Launcher (it installs Live OS for the stock app and makes no sound) and the rig's own
/// test plugins.
fn plugin_folders(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter(|e| vst2::resolve::library_path(&e.path()).is_ok())
        .filter_map(|e| e.file_name().to_str().map(|s| s.to_string()))
        .filter(|n| !n.contains("Plugin Manager") && !n.contains("Live OS Launcher") && !n.starts_with("Rig POC"))
        .collect();
    v.sort_by_key(|n| sounds::short_name(n).to_lowercase());
    v
}

/// Where a host keeps its rotary speed: the parameter, and the plugin values for slow and fast
/// (None until they are known).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RotarySpeed {
    index: i32,
    values: Option<(f32, f32)>,
}

/// The rotary speed parameter of `plugin`, from its parameters: a device's "Rotary Speed", an
/// organ's "Leslie" knob (Stop, Slow, Fast: the setBfree Organ package), or the "Motor" of a
/// Leslie effect (setBfree's Whirl: 0 stop, 1 slow, 2 fast, shown as a number, so its values
/// are known here).
fn rotary_speed(plugin: &str, params: &[hostlink::ctl::Param]) -> Option<RotarySpeed> {
    if let Some(p) = params.iter().find(|p| p.name == "Rotary Speed" || p.name == "Leslie") {
        return Some(RotarySpeed { index: p.index, values: None });
    }
    let leslie = plugin.to_lowercase().contains("leslie");
    params.iter().find(|p| leslie && p.name == "Motor").map(|p| RotarySpeed { index: p.index, values: Some((0.5, 1.0)) })
}

/// The values the trial sets parameters to while it looks for the one that shows a word.
const ROTARY_TRIES: [f32; 7] = [0.0, 0.5, 1.0, 0.25, 0.75, 0.4, 0.6];

/// Finds which values of parameter `index` on slot `s` show Slow and Fast (tried once per host),
/// then puts back `was`. None when it shows neither.
fn rotary_values(h: &mut dyn Hosts, s: usize, index: i32, was: f32) -> Option<(f32, f32)> {
    let (mut slow, mut fast) = (None, None);
    for v in ROTARY_TRIES {
        if let Some(Resp::Param { param }) = h.call(s, Req::SetParam { index, value: v }) {
            match param.display.as_str() {
                "Slow" if slow.is_none() => slow = Some(v),
                "Fast" if fast.is_none() => fast = Some(v),
                _ => {}
            }
        }
        if slow.is_some() && fast.is_some() {
            break;
        }
    }
    h.call(s, Req::SetParam { index, value: was });
    slow.zip(fast)
}

/// Sets parameter `index` on slot `s` to the first tried value that shows `want`; left as it
/// was when none does.
fn set_by_display(h: &mut dyn Hosts, s: usize, index: i32, want: &str) {
    let was = match h.call(s, Req::Params { first: index, count: 1 }) {
        Some(Resp::Params { params }) => params.first().map(|p| p.value),
        _ => None,
    };
    for v in ROTARY_TRIES {
        if let Some(Resp::Param { param }) = h.call(s, Req::SetParam { index, value: v }) {
            if param.display == want {
                return;
            }
        }
    }
    if let Some(was) = was {
        h.call(s, Req::SetParam { index, value: was });
    }
}
