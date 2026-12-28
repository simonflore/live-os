// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! lived's command line.

use super::*;

pub(super) struct Args {
    pub(super) rt: bool,
    pub(super) block: u32,
    pub(super) periods: usize,
    pub(super) alsa_out: Option<String>,
    pub(super) alsa_in: Option<String>,
    /// The codec channels (from 0) of the line in, left and right.
    pub(super) line_channels: (usize, usize),
    pub(super) midi_in: Vec<String>,
    pub(super) surface_out: Option<String>,
    pub(super) din_out: Option<String>,
    pub(super) set: PathBuf,
    pub(super) sounds: PathBuf,
    pub(super) plugins: PathBuf,
    pub(super) sock: PathBuf,
    pub(super) control: PathBuf,
    pub(super) position: PathBuf,
    /// MAIN VOLUME's last report, kept between runs (`live::volume`).
    pub(super) volume: PathBuf,
    pub(super) vsthost: Option<PathBuf>,
    pub(super) footswitch_cc: u8,
    pub(super) din_in: Option<String>,
    /// Sequencer clients to take pedals from, by a word of their name.
    pub(super) pedal_clients: Vec<String>,
    /// Variables for the plugin hosts (`--plugin-env KEY=VALUE`), over the plugin-env file's.
    pub(super) plugin_env: Vec<(String, String)>,
    pub(super) next_din: Option<(u8, u8)>,
}

pub(super) fn parse(argv: &[String]) -> Result<Args, String> {
    let mut a = Args {
        rt: false,
        block: 64,
        periods: 3,
        alsa_out: None,
        alsa_in: None,
        line_channels: (0, 1),
        midi_in: Vec::new(),
        surface_out: None,
        din_out: None,
        set: PathBuf::from("/storage/mpc-live-os/setlist.json"),
        sounds: PathBuf::from(rig::sounds::DEVICE_DIR),
        plugins: PathBuf::from("/storage/VST2 Plugins"),
        sock: PathBuf::from(ENGINE_SOCK),
        control: PathBuf::from(rig::control::CONTROL_SOCK),
        position: PathBuf::from("/storage/mpc-live-os/live/position"),
        volume: PathBuf::from("/storage/mpc-live-os/live/volume"),
        vsthost: None,
        footswitch_cc: 69,
        din_in: None,
        pedal_clients: vec!["FootCtrl".into(), "Chocolate".into(), "M-VAVE".into(), "CuVave".into()],
        plugin_env: Vec::new(),
        next_din: None,
    };
    let mut it = argv.iter();
    while let Some(f) = it.next() {
        let mut val = || it.next().cloned().ok_or_else(|| format!("{f} needs a value"));
        match f.as_str() {
            "--rt" => a.rt = true,
            "--block" => a.block = val()?.parse().map_err(|_| "--block: a number")?,
            "--periods" => a.periods = val()?.parse().map_err(|_| "--periods: a number")?,
            "--alsa-out" => a.alsa_out = Some(val()?),
            "--alsa-in" => a.alsa_in = Some(val()?),
            // Counted from 1: "1,2" is the first pair; "1,1" puts a mono source on both sides.
            "--line-channels" => {
                let v = val()?;
                a.line_channels = v
                    .split_once(',')
                    .and_then(|(l, r)| Some((l.trim().parse::<usize>().ok()?.checked_sub(1)?, r.trim().parse::<usize>().ok()?.checked_sub(1)?)))
                    .ok_or_else(|| format!("--line-channels {v}: want two channels from 1, e.g. 1,2"))?;
            }
            "--midi-in" => a.midi_in.push(val()?),
            "--surface-out" => a.surface_out = Some(val()?),
            "--din-out" => a.din_out = Some(val()?),
            "--set" => a.set = val()?.into(),
            "--sounds" => a.sounds = val()?.into(),
            "--plugins" => a.plugins = val()?.into(),
            "--sock" => a.sock = val()?.into(),
            "--control" => a.control = val()?.into(),
            "--position" => a.position = val()?.into(),
            "--volume" => a.volume = val()?.into(),
            "--vsthost" => a.vsthost = Some(val()?.into()),
            "--din-in" => a.din_in = Some(val()?),
            "--pedal-client" => a.pedal_clients.push(val()?),
            "--plugin-env" => {
                let v = val()?;
                let (k, x) = v.split_once('=').ok_or_else(|| "--plugin-env takes KEY=VALUE".to_string())?;
                a.plugin_env.push((k.to_string(), x.to_string()));
            }
            "--next-din" => {
                let v = val()?;
                let b: Vec<u8> = v.split_whitespace().filter_map(|x| u8::from_str_radix(x, 16).ok()).collect();
                match b[..] {
                    [st, d1] if st >= 0x80 && d1 < 0x80 => a.next_din = Some((st, d1)),
                    _ => return Err(format!("--next-din: want \"<status hex> <d1 hex>\", got '{v}'")),
                }
            }
            "--footswitch-cc" => a.footswitch_cc = val()?.parse().map_err(|_| "--footswitch-cc: 0..127")?,
            _ => return Err(format!("unknown argument {f}")),
        }
    }
    Ok(a)
}
