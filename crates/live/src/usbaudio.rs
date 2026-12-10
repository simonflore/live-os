// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! USB audio inputs: a class-compliant USB mic or interface on a USB port, found as it is plugged
//! in, as a voice for the sounds that take the line in (a vocoder). The audio itself goes through
//! `engine::usbin`.
//!
//! Reported (the kernel's `/proc/asound/cards`): each card has a line " N [id ]: driver - name";
//! USB devices have the driver "USB-Audio", and a card with capture has a `pcmDc` folder.
//! Seen 2026-12-06: the surface is a USB-Audio card without PCM, and card 2 (the UAC2 gadget, the
//! MPC as an interface for a computer) has another driver, so neither is taken. Ours
//! (2026-12-09): the first USB capture device found is used. Not yet seen with a USB mic on the
//! unit.

use std::path::Path;

/// A USB capture device found in `/proc/asound`.
#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub name: String,
    /// "hw:3,0".
    pub dev: String,
}

/// The USB capture devices, in card order, except the cards in `skip`.
pub fn scan(asound: &Path, skip: &[u32]) -> Vec<Found> {
    let Ok(cards) = std::fs::read_to_string(asound.join("cards")) else { return Vec::new() };
    let mut out = Vec::new();
    for line in cards.lines() {
        let Some((num, rest)) = line.trim_start().split_once(' ') else { continue };
        let Ok(card) = num.parse::<u32>() else { continue };
        if skip.contains(&card) {
            continue;
        }
        let Some((_, desc)) = rest.split_once("]: ") else { continue };
        let Some((driver, name)) = desc.split_once(" - ") else { continue };
        if driver.trim() != "USB-Audio" {
            continue;
        }
        let mut devs: Vec<u32> = std::fs::read_dir(asound.join(format!("card{card}")))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| e.file_name().to_str()?.strip_prefix("pcm")?.strip_suffix('c')?.parse().ok())
            .collect();
        devs.sort_unstable();
        if let Some(d) = devs.first() {
            out.push(Found { name: name.trim().to_string(), dev: format!("hw:{card},{d}") });
        }
    }
    out
}

/// The USB input in use, as the brain shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Status {
    /// The device, while it is open.
    pub device: Option<Device>,
    /// Counts changes, so readers know when to look again.
    pub gen: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Device {
    pub name: String,
    pub rate: u32,
    pub channels: u32,
}

impl Device {
    /// "Yeti Stereo Microphone · 48 kHz mono".
    pub fn label(&self) -> String {
        let khz = if self.rate % 1000 == 0 { format!("{}", self.rate / 1000) } else { format!("{:.1}", self.rate as f64 / 1000.0) };
        let ch = match self.channels {
            1 => "mono".to_string(),
            2 => "stereo".to_string(),
            n => format!("{n} ch, 1+2"),
        };
        format!("{} · {khz} kHz {ch}", self.name)
    }
}

impl Status {
    pub fn set(&mut self, device: Option<Device>) {
        if self.device != device {
            self.device = device;
            self.gen += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usb_mics_are_found_and_the_codec_surface_and_gadget_are_not() {
        let root = std::env::temp_dir().join(format!("usbaudio-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("cards"),
            " 0 [ACVR2          ]: simple-card - ACVR2\n                      ACVR2\n \
             1 [Key37          ]: USB-Audio - MPC Key 37\n                      Akai Pro MPC Key 37 at usb-xhci-hcd.0.auto-1, full speed\n \
             2 [UAC2Gadget     ]: UAC2_Gadget - UAC2_Gadget\n                      UAC2_Gadget 0\n \
             3 [Mic            ]: USB-Audio - Yeti Stereo Microphone\n                      Blue Microphones Yeti Stereo Microphone at usb-xhci, full speed\n \
             4 [Phones         ]: USB-Audio - USB Headphones\n                      Some headphones\n\
             10 [Scarlett       ]: USB-Audio - Scarlett 2i2 4th Gen\n                      Focusrite\n",
        )
        .unwrap();
        for d in ["card0/pcm0c", "card0/pcm0p", "card2/pcm0c", "card3/pcm0p", "card3/pcm0c", "card4/pcm0p", "card10/pcm1c", "card10/pcm0p"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::create_dir_all(root.join("card1")).unwrap();
        assert_eq!(
            scan(&root, &[0, 1]),
            vec![Found { name: "Yeti Stereo Microphone".into(), dev: "hw:3,0".into() }, Found { name: "Scarlett 2i2 4th Gen".into(), dev: "hw:10,1".into() }]
        );
        assert_eq!(scan(&root, &[3]).len(), 1);
        let _ = std::fs::remove_dir_all(&root);
        assert!(scan(&root, &[]).is_empty(), "no /proc/asound (the Mac)");
    }

    #[test]
    fn a_device_reads_as_its_name_rate_and_channels() {
        assert_eq!(Device { name: "Yeti".into(), rate: 48000, channels: 1 }.label(), "Yeti · 48 kHz mono");
        assert_eq!(Device { name: "2i2".into(), rate: 44100, channels: 2 }.label(), "2i2 · 44.1 kHz stereo");
        assert_eq!(Device { name: "X".into(), rate: 96000, channels: 4 }.label(), "X · 96 kHz 4 ch, 1+2");
        let mut s = Status::default();
        s.set(None);
        assert_eq!(s.gen, 0);
        s.set(Some(Device { name: "Yeti".into(), rate: 48000, channels: 1 }));
        assert_eq!(s.gen, 1);
    }
}
