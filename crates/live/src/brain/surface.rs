// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! What the hardware does: buttons, pads, Q-Links, the wheel.

use super::*;

impl Brain {
    pub(super) fn next(&mut self, h: &mut dyn Hosts, o: &mut dyn Out) {
        // While trying presets, + and a footswitch tap go to the next preset, as the wheel does.
        if self.trying.is_some() {
            return self.try_move(1, h, o);
        }
        if let Some(p) = self.set.next_position(self.pos) {
            self.go(p, h, o);
        }
    }

    /// Something from the surface.
    pub fn surface(&mut self, e: FromRender, h: &mut dyn Hosts, o: &mut dyn Out) {
        self.surface_event(e, h, o);
        if std::mem::take(&mut self.fx_due) {
            self.render_fx(o);
            self.tell_clock(o);
        }
    }

    pub(super) fn surface_event(&mut self, e: FromRender, h: &mut dyn Hosts, o: &mut dyn Out) {
        if self.help_event(&e) {
            if !matches!(e, FromRender::Button { button: Button::Stop, down: true }) {
                return;
            }
        }
        match e {
            FromRender::PortProgram { port, msg } => self.port_program(port, msg, h, o),
            FromRender::PortCc { port, msg } => {
                if self.device_control(port, msg, h, o) {
                    return;
                }
                let (cc, v) = match msg[0] & 0xF0 {
                    0xB0 => (msg[1], msg[2]),
                    0xD0 => (128, msg[1]),
                    _ => return,
                };
                if self.learning_cc && msg[0] & 0xF0 == 0xB0 {
                    self.learn_cc(msg, o);
                }
                let src = sounds::MorphSource::Cc { port, cc };
                if std::mem::take(&mut self.morph_learn_cc) {
                    self.morph_learn(Some(src), h, o);
                }
                self.morph_moved(src, v as f32 / 127.0);
            }
            FromRender::Control(m) => {
                let (src, v) = if m[0] & 0xF0 == 0xD0 { (sounds::MorphSource::Aftertouch, m[1]) } else { (sounds::MorphSource::Wheel, m[2]) };
                self.morph_moved(src, v as f32 / 127.0);
            }
            FromRender::Next => {
                self.changed = true;
                self.next(h, o)
            }
            FromRender::Prev if self.trying.is_some() => {
                self.changed = true;
                self.try_move(-1, h, o)
            }
            FromRender::Prev => {
                self.changed = true;
                self.command(Cmd::Prev, h, o)
            }
            FromRender::Key(n) => {
                self.harmony_note(n);
                if let Some(first) = self.learning {
                    self.changed = true;
                    match first {
                        None => {
                            self.learning = Some(Some(n));
                            self.message = "Now the highest key".into();
                        }
                        Some(lo) => {
                            self.learning = None;
                            self.set_zone(lo.min(n), lo.max(n), o);
                            self.message = format!("Zone {} to {}", note_name(lo.min(n)), note_name(lo.max(n)));
                        }
                    }
                    self.pad_lights(o);
                }
            }
            // Ours: on the Sound page the Q-Links shape the parameter page shown; elsewhere they
            // reach only the step's pinned Perform Q-Links.
            FromRender::Knob { knob, delta } if self.sample_hands() => self.sample_knob(knob, delta as i32, o),
            FromRender::Wheel(d) if self.sample_hands() => self.sample_wheel(d as i32, o),
            FromRender::Knob { knob, delta } => {
                let d = delta as i32;
                if self.pin_touch == Some(knob) {
                    self.pin_touch = None;
                }
                self.knob_gain = self.accel.gain(knob, d, Instant::now());
                if self.arp_held {
                    self.arp_knob(knob, d, o);
                } else if self.screen == "play" {
                    self.play_knob(knob, d, h, o);
                } else if self.screen == "sound" {
                    self.knob(knob, d, h, o);
                } else {
                    self.perform_knob(knob, d, h);
                }
                self.knob_gain = 1.0;
                self.changed = true;
            }
            FromRender::KnobTouch { knob, down } => {
                self.touched = if down { knob } else if self.touched == knob { 0 } else { self.touched };
                if down {
                    self.pin_touch = (self.shift && self.screen == "sound").then_some(knob);
                } else if self.pin_touch.take() == Some(knob) {
                    self.pin_knob(knob, h); // SHIFT + touch without turning
                }
                self.changed = true;
            }
            FromRender::Wheel(d) if self.trying.is_some() => {
                if self.shift {
                    self.try_letter(d.signum() as i32, h, o);
                } else {
                    self.try_move(d.signum() as i32, h, o);
                }
            }
            FromRender::Wheel(d) if self.wheel.is_some() => {
                let (cmd, step) = self.wheel.clone().expect("checked");
                let v = d as f32 * step;
                let n = if step.fract() == 0.0 { format!("{}", v as i32) } else { format!("{v}") };
                match serde_json::from_str::<Cmd>(&cmd.replace("%D", &n)) {
                    Ok(c) if !matches!(c, Cmd::Wheel { .. }) => self.command(c, h, o),
                    _ => self.wheel = None,
                }
                self.changed = true;
            }
            FromRender::Wheel(d) if self.screen == "play" => {
                self.play_wheel(d as i32, h);
                self.changed = true;
            }
            FromRender::Wheel(_) if self.screen != "sound" => {}
            FromRender::Wheel(d) => {
                if self.shift {
                    self.turn_page(d as i32, h, o);
                } else {
                    self.step_program(d.signum() as i32, h, o);
                }
                self.changed = true;
            }
            // On stage pads 1-16 pick the song's steps (Ours, after Gig Performer's and Camelot's
            // scene pads); on the Sound page they pick sounds and sections.
            FromRender::Pad { pad, velocity } if self.seq.held => self.parts_pad(pad, velocity, h, o),
            // Play: pick a sound and switch sounds on and off, unless the song's pads play samples.
            FromRender::Pad { pad, velocity } if self.screen == "play" && self.song_pads().is_empty() => {
                if velocity > 0 {
                    self.play_pad(pad, h, o);
                    self.changed = true;
                }
            }
            FromRender::Pad { pad, velocity } if self.screen != "sound" => {
                if velocity > 0 {
                    if let Some(p) = self.set.step_position(self.pos.song, pad as usize - 1) {
                        self.go(p, h, o);
                    }
                }
            }
            FromRender::Pad { pad, velocity } if velocity > 0 => {
                if pad <= 8 {
                    self.select(pad as usize - 1, h, o);
                } else {
                    self.pick_section((self.section / 8) * 8 + pad as usize - 9, h, o);
                }
                self.changed = true;
            }
            FromRender::Pad { .. } => {}
            FromRender::NotePad { pad, down } => self.note_pad(pad, down, o),
            FromRender::Retire(addr) => self.retire_kit(addr),
            FromRender::SamplePad(pad) => {
                if self.screen == "padboard" && self.board_selected != pad {
                    self.board_selected = pad;
                    self.changed = true;
                }
            }
            // SAFETY: the render loop hands back each box of parts it got from `tell_parts` once.
            FromRender::RetireParts(addr) => drop(unsafe { crate::parts::from_addr(addr) }),
            FromRender::Tap { pad, velocity, at } => {
                let fx = self.desk.tap(pad, velocity, at);
                self.take_effect(fx, o);
            }
            FromRender::Held(m) => self.keys_held = m,
            FromRender::Playhead(at) => {
                self.desk.set_playhead(at);
                self.changed = true;
            }
            FromRender::VolumeWaiting(Some(at)) => {
                self.say(&format!("MAIN VOLUME: turn it to {}% to take over", (at as u32 * 100 + 63) / 127));
            }
            FromRender::VolumeWaiting(None) => {
                if self.message.starts_with("MAIN VOLUME") {
                    self.say("");
                }
            }
            FromRender::MidiIn(_) | FromRender::Pedal(_) => self.pedal(e, h, o, Instant::now()),
            FromRender::Button { button, down } => {
                if button == Button::Shift {
                    self.shift = down;
                    return;
                }
                // In a song with parts: TRACK MUTE held makes the pads the parts pads, NEXT SEQ
                // held while they play vamps (docs/sequencer.md).
                if button == Button::TrackMute && (self.seq.held || (down && self.parts().is_some())) {
                    self.power.other_control();
                    self.parts_hold(down, h, o);
                    return;
                }
                if button == Button::NextSeq && (self.seq.vamp || (down && self.seq.playing && self.parts().is_some())) {
                    self.power.other_control();
                    self.vamp_button(down, o);
                    return;
                }
                if button == Button::Arp {
                    self.power.other_control();
                    self.arp_button(down, o);
                    return;
                }
                if !down {
                    return;
                }
                self.changed = true;
                // Another button: the player is doing something else, so "Power off?" goes.
                self.power.other_control();
                match button {
                    // On Chop and Clean: the push snaps to zero, PLAY hears the slice, STOP stops it.
                    Button::WheelPush if self.sample_hands() => self.samples_op(rig::samples::SampleOp::Snap, o),
                    Button::PlayStart if self.sample_hands() => {
                        let slice = self.desk.selected_slice();
                        self.samples_op(rig::samples::SampleOp::Play { slice }, o)
                    }
                    Button::Stop if self.sample_hands() => self.samples_op(rig::samples::SampleOp::Stop, o),
                    Button::KeyRanges => self.command(Cmd::LearnZone, h, o),
                    // SHIFT + 16 LEVELS: the pads play notes, as MPC OS's Notes (Pad Perform).
                    Button::Levels16 if self.shift => self.toggle_pads(o),
                    Button::Levels16 => self.command(Cmd::KeybedAux, h, o),
                    Button::BankA | Button::BankB | Button::BankC | Button::BankD
                        if self.note_bank_button([Button::BankA, Button::BankB, Button::BankC, Button::BankD].iter().position(|&x| x == button).unwrap_or(4), o) => {}
                    // The keybed by octaves (2026-12-08); SHIFT: the selected sound.
                    Button::OctDown if self.shift => self.command(Cmd::Transpose { delta: -12 }, h, o),
                    Button::OctUp if self.shift => self.command(Cmd::Transpose { delta: 12 }, h, o),
                    Button::OctDown => self.command(Cmd::KeybedOctave { delta: -1 }, h, o),
                    Button::OctUp => self.command(Cmd::KeybedOctave { delta: 1 }, h, o),
                    Button::TrackMute => self.command(Cmd::Mute, h, o),
                    Button::Copy => self.command(Cmd::OwnSounds, h, o),
                    // While trying presets the push keeps the one playing, as Add to song.
                    Button::WheelPush if self.trying.is_some() => {
                        if self.save_mode != SaveMode::Locked {
                            self.try_keep(h, o);
                        }
                    }
                    Button::WheelPush if self.screen == "play" && self.play_push(h, o) => {}
                    Button::WheelPush => self.command(Cmd::Save, h, o),
                    Button::Sounds => self.ask_screen("sound", o),
                    // Simple mode: MAIN on Play swaps the song's sounds and its chords.
                    Button::Main if self.screen == "play" => self.set_notes(!self.notes_on()),
                    Button::Main => self.ask_screen("perform", o),
                    Button::Browser => self.ask_screen("browser", o),
                    // SHIFT + NEXT SEQ: a Jam, a blank song right after this one with the sounds
                    // playing; the screen adds it to the set (ours, 2026-12-11).
                    Button::NextSeq if self.shift => self.ask_screen("jam", o),
                    Button::NextSeq => self.ask_screen("setlist", o),
                    // Ours, by their printed labels (2026-12-08).
                    Button::Plus => self.pedal_action(if self.shift { Action::NextSong } else { Action::NextStep }, h, o),
                    Button::Minus => self.pedal_action(if self.shift { Action::PrevSong } else { Action::PrevStep }, h, o),
                    Button::PlayStart => {
                        if let Some(p) = self.set.song_position(self.pos.song) {
                            self.go(p, h, o);
                        }
                        self.restart_transport(o);
                        // A song with parts: they start from bar 1, after the count-in in a Grid song.
                        self.start_parts(true, o);
                    }
                    // PLAY: the parts start now, without a count-in (they already play: nothing).
                    Button::Play if self.parts().is_some() => {
                        if self.seq.playing {
                            self.say("Parts already playing · STOP stops them");
                        } else {
                            self.start_parts(false, o);
                        }
                    }
                    // STOP while parts play stops them (at the bar, a second press now); else Panic.
                    Button::Stop if self.seq.playing && self.parts().is_some() => self.stop_parts(o),
                    Button::Latch => self.latch_button(o),
                    Button::Stop => self.command(Cmd::Panic, h, o),
                    // Ours (2026-12-08): NOTE REPEAT is always rotary slow/fast for every organ,
                    // on any page; it lights while fast.
                    Button::NoteRepeat => {
                        self.rotary(h);
                        self.button_lights(o);
                    }
                    Button::QLink => {
                        if self.screen != "sound" {
                            self.ask_screen("sound", o);
                        }
                        if self.quick_on {
                            self.section = 0;
                            self.page = 0;
                            self.refresh(h);
                        } else {
                            self.message = "No quick page yet: tap QUICK on a Q-Link to put it there".into();
                        }
                    }
                    Button::Mixer => self.ask_screen("mixer", o),
                    Button::Menu => self.ask_screen("global", o),
                    Button::TrackEdit => self.ask_screen("touch", o),
                    Button::FullLevel => self.command(Cmd::Curve, h, o),
                    // Ours: ERASE is Panic and nothing else. The engine ran its Panic before it
                    // sent the button on, so only the brain's own part is left, and no Panic goes
                    // back to the engine. What the step does not play leaves the mix at once,
                    // as with the screen's PANIC.
                    Button::Erase => {
                        self.midi_panic();
                        self.quiet_left(o);
                    }
                    Button::Rec => self.command(Cmd::LearnCc, h, o),
                    Button::SampleEdit => {
                        self.ask_screen("sound", o);
                        self.command(Cmd::Insert, h, o);
                    }
                    Button::TapTempo => self.tap_tempo(Instant::now()),
                    Button::TcOnOff => self.toggle_scene(h, o),
                    Button::BankA | Button::BankB | Button::BankC | Button::BankD if self.screen == "sound" => {
                        let b = [Button::BankA, Button::BankB, Button::BankC, Button::BankD].iter().position(|&x| x == button).unwrap_or(0);
                        if b * 8 < self.sections.len() {
                            self.section = b * 8;
                            self.page = 0;
                            self.refresh(h);
                            self.pad_lights(o);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    /// While help is open: a control the player touches is explained instead of acting. True
    /// when `e` was taken for help. The keys, footswitch, pedals and MIDI always play; STOP is
    /// explained and still stops.
    pub(super) fn help_event(&mut self, e: &FromRender) -> bool {
        let Some(until) = self.help_until else { return false };
        let now = Instant::now();
        if now > until {
            self.help_until = None;
            return false;
        }
        let name = match *e {
            FromRender::Button { button, down } => {
                if button == Button::Shift {
                    self.shift = down;
                }
                if !down {
                    return true;
                }
                format!("{button:?}")
            }
            FromRender::Pad { pad, velocity } => {
                if velocity == 0 {
                    return true;
                }
                format!("pad:{pad}")
            }
            FromRender::KnobTouch { knob, down } => {
                if !down {
                    return true;
                }
                format!("qlink:{knob}")
            }
            FromRender::Wheel(d) => format!("wheel:{}", d.signum()),
            _ => return false,
        };
        self.help_until = Some(now + HELP_IDLE);
        self.screen_ask = format!("help:{name}");
        self.screen_seq = self.screen_seq.wrapping_add(1);
        self.changed = true;
        true
    }

    pub(super) fn ask_screen(&mut self, name: &str, o: &mut dyn Out) {
        self.screen_ask = name.into();
        self.screen_seq = self.screen_seq.wrapping_add(1);
        if matches!(name, "global" | "jam" | "set" | "pads" | "pads-off") {
            // A sheet over whatever page is up.
        } else if name.starts_with("scroll:") {
            // A turn of the wheel for the list on the screen's sheet: the page stays as it is.
            return;
        } else if name != "setlist" && name != "perform" && name != "mixer" {
            self.screen = "sound".into();
        } else {
            self.screen = name.into();
        }
        // What the pads do follows the page (samples and notes leave the Sound page alone).
        self.refresh_pads(false, o);
    }
}
