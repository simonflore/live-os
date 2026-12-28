// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The controls Live OS knows, by what they do on the panel rather than by the bytes a model
//! sends for them. The engine, the brain and the screen only ever speak of these; which note or
//! CC stands for each is a model's surface map (`SurfaceMap`, one per model in `models/`).
//!
//! A button another model has and the Key 37 G2 has not gets a new variant here (and a topic in
//! `crates/ui/help/buttons.md`, which a test asks for), then its number in that model's map.

/// The surface buttons, by the Key 37 G2 panel's labels (Seen 2026-12-07, docs/HARDWARE.md).
#[derive(Copy, Clone, Debug, PartialEq, Eq, Hash)]
pub enum Button {
    OctDown, OctUp, Automation, Copy, FullLevel, Levels16, Erase, NoteRepeat,
    BankA, BankB, BankC, BankD, Sounds, Menu, Main, TrackEdit, GridEdit, Mixer, QLink, Undo,
    Arp, Latch, WheelPush, Minus, Plus, Browser, TapTempo, TcOnOff, Shift, SampleEdit, Arrange,
    TrackMute, NextSeq, KeyRanges, Rec, Overdub, Stop, Play, PlayStart,
}

impl Button {
    /// Every button, in the order of the enum.
    pub const ALL: [Button; 39] = [
        Button::OctDown, Button::OctUp, Button::Automation, Button::Copy, Button::FullLevel,
        Button::Levels16, Button::Erase, Button::NoteRepeat, Button::BankA, Button::BankB,
        Button::BankC, Button::BankD, Button::Sounds, Button::Menu, Button::Main,
        Button::TrackEdit, Button::GridEdit, Button::Mixer, Button::QLink, Button::Undo,
        Button::Arp, Button::Latch, Button::WheelPush, Button::Minus, Button::Plus,
        Button::Browser, Button::TapTempo, Button::TcOnOff, Button::Shift, Button::SampleEdit,
        Button::Arrange, Button::TrackMute, Button::NextSeq, Button::KeyRanges, Button::Rec,
        Button::Overdub, Button::Stop, Button::Play, Button::PlayStart,
    ];
}

/// Which of the surface's two MIDI ports a write goes to. Seen 2026-12-07 on the Key 37 G2: the
/// surface is one USB MIDI device with a "Public" port (0) and a "Private" port (1).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Port {
    Public,
    Private,
    /// Both, for a light nobody has pinned to one port yet.
    Both,
}
