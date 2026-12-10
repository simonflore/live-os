// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
use crate::abi::{
    opcodes::*, AEffect, PluginMain, VstPinProperties, VstSpeakerArrangement,
    MAGIC, MAX_EFFECT_NAME_LEN, MAX_PARAM_STR_LEN, MAX_PROG_NAME_LEN, MAX_PRODUCT_STR_LEN, MAX_VENDOR_STR_LEN,
    SPEAKER_ARR_EMPTY, SPEAKER_ARR_MONO, SPEAKER_ARR_STEREO,
};
use crate::host::{host_callback, HostState};
use crate::{MidiEvent, PluginError, PluginState, MAX_EVENTS};
use crate::abi::flags;
use crate::abi::{VstEvent, VstEvents, VstMidiEvent, MIDI_TYPE};
use libloading::Library;
use std::ffi::CString;
use std::os::raw::c_void;
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::Mutex;

/// The working directory is process-wide: loads that change it take this lock.
static CWD_LOCK: Mutex<()> = Mutex::new(());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PluginInfo {
    pub num_inputs: i32,
    pub num_outputs: i32,
    pub num_params: i32,
    pub num_programs: i32,
    pub flags: i32,
    pub unique_id: i32,
}

/// One loaded plugin instance. The library stays loaded for as long as the effect lives.
pub struct Plugin {
    effect: *mut AEffect,
    path: std::sync::Arc<PathBuf>,
    host: Box<HostState>,
    processing: bool,
    max_block: usize,
    /// Preallocated in `open_like_mpc`: MIDI events, the VstEvents block (header words plus
    /// MAX_EVENTS pointers), silent extra channels and the channel pointer arrays.
    midi: Vec<VstMidiEvent>,
    events: Vec<usize>,
    scratch: Vec<Vec<f32>>,
    in_ptrs: Vec<*mut f32>,
    out_ptrs: Vec<*mut f32>,
    // Dropped last: the effect's code lives in it.
    _lib: Library,
}

/// Runs `f` with the working directory set to `dir`, restoring it afterwards.
fn in_dir<T>(dir: Option<&Path>, f: impl FnOnce() -> T) -> T {
    let _g = CWD_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let prev = std::env::current_dir().ok();
    let changed = dir.map_or(false, |d| std::env::set_current_dir(d).is_ok());
    let r = f();
    if changed {
        if let Some(p) = prev {
            let _ = std::env::set_current_dir(p);
        }
    }
    r
}

fn c_buf_to_string(buf: &[u8]) -> String {
    let end = buf.iter().position(|b| *b == 0).unwrap_or(buf.len());
    String::from_utf8_lossy(&buf[..end]).trim().to_string()
}

impl Plugin {
    pub fn load(path: &Path) -> Result<Plugin, PluginError> {
        // Existence is checked only when dlopen fails: macOS system libraries live in the dyld
        // cache and have no file on disk.
        let lib = unsafe { Library::new(path) }.map_err(|e| {
            if path.exists() { PluginError::NotALibrary(e.to_string()) } else { PluginError::NotFound }
        })?;
        let main: PluginMain = unsafe {
            *lib.get::<PluginMain>(b"VSTPluginMain\0").map_err(|_| PluginError::NoEntryPoint)?
        };
        // Contract: the working directory is the plugin folder during creation only.
        let dir = path.parent().filter(|d| !d.as_os_str().is_empty());
        let effect = in_dir(dir, || unsafe { main(host_callback) });
        if effect.is_null() {
            return Err(PluginError::NullEffect);
        }
        let e = unsafe { &mut *effect };
        if e.magic != MAGIC || e.resvd2 != 0 {
            return Err(PluginError::BadMagic);
        }
        if e.object.is_null() || e.dispatcher.is_none() {
            return Err(PluginError::NullEffect);
        }
        let mut host = Box::new(HostState::new(44100.0, 128));
        e.resvd1 = &mut *host as *mut HostState as isize;
        Ok(Plugin {
            effect,
            path: std::sync::Arc::new(path.to_path_buf()),
            host,
            processing: false,
            max_block: 0,
            midi: Vec::new(),
            events: Vec::new(),
            scratch: Vec::new(),
            in_ptrs: Vec::new(),
            out_ptrs: Vec::new(),
            _lib: lib,
        })
    }

    pub fn info(&self) -> PluginInfo {
        self.ctl().info()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A handle for control calls from another thread while this instance processes (`Ctl`).
    /// It must not be used after the `Plugin` is dropped.
    pub fn ctl(&self) -> Ctl {
        Ctl { effect: self.effect, path: self.path.clone() }
    }

    /// The raw effect, for test introspection.
    #[doc(hidden)]
    pub fn effect_ptr(&self) -> *mut AEffect {
        self.effect
    }

    pub(crate) fn dispatch(&self, opcode: i32, index: i32, value: isize, p: *mut c_void, opt: f32) -> isize {
        self.ctl().dispatch(opcode, index, value, p, opt)
    }

    fn can_do(&self, what: &str) -> isize {
        let s = CString::new(what).unwrap();
        self.dispatch(EFF_CAN_DO, 0, 0, s.as_ptr() as *mut c_void, 0.0)
    }

    /// Asks a plugin that answers vendor queries (`S4Q1`, the native panel
    /// interface in docs/EXTENSIONS.md): a JSON question in, a JSON answer out. None
    /// when the plugin does not answer. Never from the audio thread: the plugin takes locks.
    pub fn query(&mut self, question: &str) -> Option<String> {
        self.ctl().query(question)
    }

    fn get_string(&self, opcode: i32, index: i32, cap: usize) -> String {
        self.ctl().get_string(opcode, index, cap)
    }

    fn set_rate_and_block(&mut self, sample_rate: f32, max_block: i32) {
        self.host.sample_rate = sample_rate;
        self.host.block_size = max_block;
        self.host.time.sampleRate = sample_rate as f64;
        self.dispatch(EFF_SET_SAMPLE_RATE, 0, 0, ptr::null_mut(), sample_rate);
        self.dispatch(EFF_SET_BLOCK_SIZE, 0, max_block as isize, ptr::null_mut(), 0.0);
    }

    /// The SDK host contract's "Load sequence", items 2 to 7. `state` is applied at item 6,
    /// before prepare: program, then the bank chunk, then the individual parameters.
    pub fn open_like_mpc(
        &mut self,
        sample_rate: f32,
        max_block: i32,
        state: Option<&PluginState>,
    ) -> Result<(), PluginError> {
        let info = self.info();
        // 2. Sample rate and block size, then open.
        self.set_rate_and_block(sample_rate, max_block);
        self.dispatch(EFF_OPEN, 0, 0, ptr::null_mut(), 0.0);
        // 3. Bus queries: pin properties and speaker arrangement.
        for i in 0..info.num_inputs {
            let mut pin: VstPinProperties = unsafe { std::mem::zeroed() };
            self.dispatch(EFF_GET_INPUT_PROPERTIES, i, 0, &mut pin as *mut _ as *mut c_void, 0.0);
        }
        for i in 0..info.num_outputs {
            let mut pin: VstPinProperties = unsafe { std::mem::zeroed() };
            self.dispatch(EFF_GET_OUTPUT_PROPERTIES, i, 0, &mut pin as *mut _ as *mut c_void, 0.0);
        }
        let (mut arr_in, mut arr_out): (*mut VstSpeakerArrangement, *mut VstSpeakerArrangement) =
            (ptr::null_mut(), ptr::null_mut());
        self.dispatch(
            EFF_GET_SPEAKER_ARRANGEMENT,
            0,
            &mut arr_in as *mut _ as isize,
            &mut arr_out as *mut _ as *mut c_void,
            0.0,
        );
        // 4. "Can be automated" for every parameter, and whether it handles bypass itself.
        for i in 0..info.num_params {
            self.dispatch(EFF_CAN_BE_AUTOMATED, i, 0, ptr::null_mut(), 0.0);
        }
        self.can_do("bypass");
        // 5. Rate and block again, vendor, open a second time, program 0, category, program
        //    names, MIDI capability, latency, effect name.
        self.set_rate_and_block(sample_rate, max_block);
        self.get_string(EFF_GET_VENDOR_STRING, 0, MAX_VENDOR_STR_LEN);
        self.dispatch(EFF_OPEN, 0, 0, ptr::null_mut(), 0.0);
        self.dispatch(EFF_SET_PROGRAM, 0, 0, ptr::null_mut(), 0.0);
        self.dispatch(EFF_GET_PLUG_CATEGORY, 0, 0, ptr::null_mut(), 0.0);
        for i in 0..info.num_programs {
            self.get_string(EFF_GET_PROGRAM_NAME_INDEXED, i, MAX_PROG_NAME_LEN);
        }
        self.can_do("receiveVstMidiEvent");
        self.can_do("sendVstMidiEvent");
        self.can_do("MPE");
        let _latency = unsafe { (*self.effect).initialDelay };
        self.get_string(EFF_GET_EFFECT_NAME, 0, MAX_EFFECT_NAME_LEN);
        // 6. Saved state.
        if let Some(st) = state {
            self.apply_state(st);
        }
        // 7. Prepare: speaker arrangement, rate, block, resume, start processing.
        self.prepare(sample_rate, max_block);
        Ok(())
    }

    /// Applies a saved state to an open, running instance: program, chunk, then parameters.
    /// From the audio thread between two `process` calls, or from another thread through `ctl`.
    pub fn apply(&mut self, st: &PluginState) {
        self.apply_state(st);
    }

    /// Tells the plugin the tempo, BPM (20..=300): what it reads from the host's time info.
    pub fn set_tempo(&mut self, bpm: f64) {
        self.host.set_tempo(bpm);
    }

    /// The whole sound: the current program, the bank chunk if the plugin has one, and every
    /// parameter's value (applied after the chunk on load, so they win).
    pub fn state(&self) -> PluginState {
        self.ctl().state()
    }

    pub fn program(&self) -> i32 {
        self.ctl().program()
    }

    /// The current program's name.
    pub fn program_name(&self) -> String {
        self.ctl().program_name()
    }

    /// Every program's name, by index (`effGetProgramNameIndexed`).
    pub fn program_names(&self) -> Vec<String> {
        self.ctl().program_names()
    }

    pub fn param_name(&self, index: i32) -> String {
        self.ctl().param_name(index)
    }

    /// The parameter's unit ("dB", "%"), often empty.
    pub fn param_label(&self, index: i32) -> String {
        self.ctl().param_label(index)
    }

    /// The parameter's current value as the plugin writes it ("1.2 kHz").
    pub fn param_display(&self, index: i32) -> String {
        self.ctl().param_display(index)
    }

    fn apply_state(&mut self, st: &PluginState) {
        self.ctl().apply(st)
    }

    /// `effGetChunk` in bank form. None when the plugin has no chunk support or returns nothing.
    pub fn get_chunk(&self) -> Option<Vec<u8>> {
        self.ctl().get_chunk()
    }

    fn prepare(&mut self, sample_rate: f32, max_block: i32) {
        let info = self.info();
        self.allocate(max_block as usize);
        let mut a_in = stereo_arrangement(info.num_inputs.min(2));
        let mut a_out = stereo_arrangement(info.num_outputs.min(2));
        self.dispatch(
            EFF_SET_SPEAKER_ARRANGEMENT,
            0,
            &mut *a_in as *mut _ as isize,
            &mut *a_out as *mut _ as *mut c_void,
            0.0,
        );
        self.set_rate_and_block(sample_rate, max_block);
        self.dispatch(EFF_MAINS_CHANGED, 0, 1, ptr::null_mut(), 0.0);
        self.dispatch(EFF_START_PROCESS, 0, 0, ptr::null_mut(), 0.0);
        self.processing = true;
        // The MPC's quirk: parameter 0 goes to 1.0 or 0.0, whichever differs, and straight back.
        if info.num_params > 0 {
            let v = self.get_parameter(0);
            self.set_parameter(0, if v == 1.0 { 0.0 } else { 1.0 });
            self.set_parameter(0, v);
        }
    }

    fn allocate(&mut self, max_block: usize) {
        let info = self.info();
        self.max_block = max_block;
        self.midi = vec![VstMidiEvent::default(); MAX_EVENTS];
        // VstEvents: numEvents (padded to a word) and reserved take two pointer-sized words.
        self.events = vec![0usize; 2 + MAX_EVENTS];
        let extra = (info.num_outputs.max(0) as usize).saturating_sub(2) + info.num_inputs.max(0) as usize;
        self.scratch = (0..extra).map(|_| vec![0.0f32; max_block]).collect();
        self.in_ptrs = vec![ptr::null_mut(); info.num_inputs.max(0) as usize];
        self.out_ptrs = vec![ptr::null_mut(); info.num_outputs.max(0) as usize];
    }

    /// One block: `effProcessEvents` (always, even empty), then `processReplacing` with
    /// `out_l.len()` frames. Outputs beyond two go to silent scratch buffers. Inputs are
    /// processed in place like the MPC does: they point at the (cleared) outputs. No allocation.
    pub fn process(&mut self, events: &[MidiEvent], out_l: &mut [f32], out_r: &mut [f32]) {
        out_l.fill(0.0);
        out_r.fill(0.0);
        self.process_in_place(events, out_l, out_r);
    }

    /// `process` with audio in: `l` and `r` hold the input and get the output, processed in
    /// place (the inputs point at them), as an effect on the MPC is. No allocation.
    pub fn process_in_place(&mut self, events: &[MidiEvent], out_l: &mut [f32], out_r: &mut [f32]) {
        let frames = out_l.len();
        debug_assert_eq!(frames, out_r.len(), "channel lengths differ");
        debug_assert!(frames <= self.max_block, "more frames than the announced block size");
        let n = events.len().min(MAX_EVENTS);
        for (slot, ev) in self.midi.iter_mut().zip(&events[..n]) {
            *slot = VstMidiEvent {
                type_: MIDI_TYPE,
                byteSize: std::mem::size_of::<VstMidiEvent>() as i32,
                deltaFrames: ev.delta_frames,
                midiData: [ev.data[0], ev.data[1], ev.data[2], 0],
                ..VstMidiEvent::default()
            };
        }
        self.events[0] = 0;
        let hdr = self.events.as_mut_ptr() as *mut VstEvents;
        unsafe {
            (*hdr).numEvents = n as i32;
            (*hdr).reserved = 0;
            let list = (*hdr).events.as_mut_ptr();
            for i in 0..n {
                *list.add(i) = self.midi.as_mut_ptr().add(i) as *mut VstEvent;
            }
        }
        self.dispatch(EFF_PROCESS_EVENTS, 0, 0, hdr as *mut c_void, 0.0);

        let mut scratch = self.scratch.iter_mut();
        for (i, p) in self.out_ptrs.iter_mut().enumerate() {
            *p = match i {
                0 => out_l.as_mut_ptr(),
                1 => out_r.as_mut_ptr(),
                _ => {
                    let b = scratch.next().unwrap();
                    b[..frames].fill(0.0);
                    b.as_mut_ptr()
                }
            };
        }
        for (i, p) in self.in_ptrs.iter_mut().enumerate() {
            *p = if i < self.out_ptrs.len() {
                self.out_ptrs[i]
            } else {
                let b = scratch.next().unwrap();
                b[..frames].fill(0.0);
                b.as_mut_ptr()
            };
        }
        let e = self.effect;
        unsafe {
            if let Some(f) = (*e).processReplacing {
                f(e, self.in_ptrs.as_mut_ptr(), self.out_ptrs.as_mut_ptr(), frames as i32);
            }
        }
        self.host.advance(frames as u32);
    }

    pub fn set_program(&mut self, index: i32) {
        self.ctl().set_program(index)
    }

    pub fn get_parameter(&self, index: i32) -> f32 {
        self.ctl().get_parameter(index)
    }

    pub fn set_parameter(&mut self, index: i32, value: f32) {
        self.ctl().set_parameter(index, value)
    }

    /// Effect name, else product string, else the file stem.
    pub fn name(&self) -> String {
        self.ctl().name()
    }

    /// Stop processing, suspend, close, unload (contract item 9).
    pub fn close(self) {
        drop(self)
    }
}

/// The control calls of one instance, for a thread other than its audio thread: names, values,
/// programs, the state, vendor queries. VST2 lets a host make these calls (the editor's,
/// automation's, a preset load's) while `process` runs on the audio thread, and a plugin made
/// for DAWs expects it. Get one with `Plugin::ctl`; it must not outlive its `Plugin`.
#[derive(Clone)]
pub struct Ctl {
    effect: *mut AEffect,
    path: std::sync::Arc<PathBuf>,
}

// The plugin owns its thread safety towards these calls (the VST2 contract above).
unsafe impl Send for Ctl {}
unsafe impl Sync for Ctl {}

impl Ctl {
    pub fn info(&self) -> PluginInfo {
        let e = unsafe { &*self.effect };
        PluginInfo {
            num_inputs: e.numInputs,
            num_outputs: e.numOutputs,
            num_params: e.numParams,
            num_programs: e.numPrograms,
            flags: e.flags,
            unique_id: e.uniqueID,
        }
    }

    pub(crate) fn dispatch(&self, opcode: i32, index: i32, value: isize, p: *mut c_void, opt: f32) -> isize {
        let e = self.effect;
        unsafe { ((*e).dispatcher.unwrap())(e, opcode, index, value, p, opt) }
    }

    pub fn query(&self, question: &str) -> Option<String> {
        const MAGIC: i32 = 0x5334_5131; // "S4Q1"
        let mut cap = (question.len() + 1).max(64 * 1024);
        for _ in 0..3 {
            let mut buf = vec![0u8; cap];
            buf[..question.len()].copy_from_slice(question.as_bytes());
            let n = self.dispatch(EFF_VENDOR_SPECIFIC, MAGIC, cap as isize, buf.as_mut_ptr() as *mut c_void, 0.0);
            if n <= 0 {
                return None;
            }
            let n = n as usize;
            if n < cap {
                return Some(String::from_utf8_lossy(&buf[..n]).into_owned());
            }
            cap = n + 1;
        }
        None
    }

    pub(crate) fn get_string(&self, opcode: i32, index: i32, cap: usize) -> String {
        let mut buf = vec![0u8; cap + 64]; // slack for plugins that overrun the limit
        self.dispatch(opcode, index, 0, buf.as_mut_ptr() as *mut c_void, 0.0);
        c_buf_to_string(&buf)
    }

    pub fn state(&self) -> PluginState {
        let n = self.info().num_params.max(0);
        PluginState { program: self.program(), chunk: self.get_chunk(), params: (0..n).map(|i| (i, self.get_parameter(i))).collect() }
    }

    pub fn program(&self) -> i32 {
        self.dispatch(EFF_GET_PROGRAM, 0, 0, ptr::null_mut(), 0.0) as i32
    }

    pub fn program_name(&self) -> String {
        self.get_string(EFF_GET_PROGRAM_NAME, 0, MAX_PROG_NAME_LEN)
    }

    pub fn program_names(&self) -> Vec<String> {
        (0..self.info().num_programs.max(0)).map(|i| self.get_string(EFF_GET_PROGRAM_NAME_INDEXED, i, MAX_PROG_NAME_LEN)).collect()
    }

    pub fn param_name(&self, index: i32) -> String {
        self.get_string(EFF_GET_PARAM_NAME, index, MAX_PARAM_STR_LEN)
    }

    pub fn param_label(&self, index: i32) -> String {
        self.get_string(EFF_GET_PARAM_LABEL, index, MAX_PARAM_STR_LEN)
    }

    pub fn param_display(&self, index: i32) -> String {
        self.get_string(EFF_GET_PARAM_DISPLAY, index, MAX_PARAM_STR_LEN)
    }

    pub fn apply(&self, st: &PluginState) {
        self.dispatch(EFF_SET_PROGRAM, 0, st.program as isize, ptr::null_mut(), 0.0);
        if let Some(chunk) = &st.chunk {
            if self.info().flags & flags::PROGRAM_CHUNKS != 0 {
                // Bank form (index 0). The plugin copies the data during the call.
                self.dispatch(EFF_SET_CHUNK, 0, chunk.len() as isize, chunk.as_ptr() as *mut c_void, 0.0);
            }
        }
        for (i, v) in &st.params {
            self.set_parameter(*i, *v);
        }
    }

    pub fn get_chunk(&self) -> Option<Vec<u8>> {
        if self.info().flags & flags::PROGRAM_CHUNKS == 0 {
            return None;
        }
        let mut data: *mut c_void = ptr::null_mut();
        let n = self.dispatch(EFF_GET_CHUNK, 0, 0, &mut data as *mut _ as *mut c_void, 0.0);
        if n <= 0 || data.is_null() {
            return None;
        }
        // The plugin owns the buffer and may reuse it: copy at once.
        Some(unsafe { std::slice::from_raw_parts(data as *const u8, n as usize) }.to_vec())
    }

    pub fn set_program(&self, index: i32) {
        self.dispatch(EFF_SET_PROGRAM, 0, index as isize, ptr::null_mut(), 0.0);
    }

    pub fn get_parameter(&self, index: i32) -> f32 {
        let e = self.effect;
        unsafe { (*e).getParameter.map_or(0.0, |f| f(e, index)) }
    }

    pub fn set_parameter(&self, index: i32, value: f32) {
        let e = self.effect;
        unsafe {
            if let Some(f) = (*e).setParameter {
                f(e, index, value)
            }
        }
    }

    pub fn name(&self) -> String {
        let n = self.get_string(EFF_GET_EFFECT_NAME, 0, MAX_EFFECT_NAME_LEN);
        if !n.is_empty() {
            return n;
        }
        let n = self.get_string(EFF_GET_PRODUCT_STRING, 0, MAX_PRODUCT_STR_LEN);
        if !n.is_empty() {
            return n;
        }
        self.path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }
}

fn stereo_arrangement(channels: i32) -> Box<VstSpeakerArrangement> {
    let mut a: Box<VstSpeakerArrangement> = Box::new(unsafe { std::mem::zeroed() });
    a.type_ = match channels {
        0 => SPEAKER_ARR_EMPTY, // JUCE rejects the whole request on a type/channel mismatch
        1 => SPEAKER_ARR_MONO,
        _ => SPEAKER_ARR_STEREO,
    };
    a.numChannels = channels;
    a
}

impl Drop for Plugin {
    fn drop(&mut self) {
        if self.effect.is_null() {
            return;
        }
        if self.processing {
            self.dispatch(EFF_STOP_PROCESS, 0, 0, ptr::null_mut(), 0.0);
            self.dispatch(EFF_MAINS_CHANGED, 0, 0, ptr::null_mut(), 0.0);
            self.processing = false;
        }
        self.dispatch(EFF_CLOSE, 0, 0, ptr::null_mut(), 0.0);
        self.effect = ptr::null_mut();
    }
}
