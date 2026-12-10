// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Removable drives: USB sticks and the SD card, for the Samples page and Setups (moved here from
//! `samples::media` on 2026-12-10 so the screen can find them without the sample decoders).
//! Seen 2026-12-09: inMusic's own daemon (`/usr/libexec/edisksd`, part of the system, not the MPC
//! app) mounts a card at `/media/<volume label or serial>`, read-write (an unlabelled exFAT card:
//! `/dev/mmcblk1p1 /media/3333-6439 exfat rw,...`). The name changes with the card, so drives are
//! found in `/proc/mounts`. Ours: Live OS only reads from them; import copies into `/storage`.
//! `MEDIA` stays a place to look in case Live OS ever mounts drives itself.

use std::path::{Path, PathBuf};

pub const MEDIA: &str = "/run/mpc-live/media";
const PLACES: [&str; 4] = [MEDIA, "/media", "/run/media", "/mnt"];

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Usb,
    Sd,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drive {
    pub kind: Kind,
    pub device: String,
    pub path: PathBuf,
    pub label: String,
}

/// Drives in a `/proc/mounts` text: mount points under the usual places, an SD card when the
/// device is an mmc block device other than the internal eMMC (`mmcblk0`).
pub fn drives_in(mounts: &str) -> Vec<Drive> {
    mounts
        .lines()
        .filter_map(|l| {
            let mut f = l.split_whitespace();
            let (dev, at) = (f.next()?, f.next()?);
            let at = at.replace("\\040", " ");
            if !PLACES.iter().any(|p| at.starts_with(&format!("{p}/"))) || !dev.starts_with("/dev/") {
                return None;
            }
            let name = dev.trim_start_matches("/dev/");
            if name.starts_with("mmcblk0") {
                return None;
            }
            let kind = if name.starts_with("mmcblk") { Kind::Sd } else { Kind::Usb };
            let label = Path::new(&at).file_name()?.to_string_lossy().into_owned();
            Some(Drive { kind, device: dev.into(), path: PathBuf::from(at), label })
        })
        .collect()
}

#[cfg(test)]
mod seen {
    use super::*;

    #[test]
    fn the_units_own_sd_mount_is_an_sd_card() {
        // Seen 2026-12-09 on the Key 37 G2 (/proc/mounts, trimmed).
        let m = "/dev/mmcblk0p12 /data ext4 rw,relatime 0 0\n/dev/loop0p1 /storage exfat rw,relatime 0 0\n\
                 /dev/mmcblk1p1 /media/3333-6439 exfat rw,nosuid,nodev,noexec,relatime,nosymfollow 0 0\n\
                 /dev/sda1 /media/KINGSTON vfat rw 0 0\n";
        let d = drives_in(m);
        assert_eq!(d.len(), 2);
        assert_eq!((d[0].kind.clone(), d[0].path.to_str().unwrap()), (Kind::Sd, "/media/3333-6439"));
        assert_eq!((d[1].kind.clone(), d[1].label.as_str()), (Kind::Usb, "KINGSTON"));
    }
}

pub fn drives() -> Vec<Drive> {
    drives_in(&std::fs::read_to_string("/proc/mounts").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_sticks_and_cards_but_not_the_internal_drive() {
        let m = "/dev/mmcblk0p9 /storage exfat rw 0 0\n\
                 /dev/sda1 /run/mpc-live/media/KINGSTON vfat ro 0 0\n\
                 /dev/mmcblk1p1 /media/SD\\040CARD exfat ro 0 0\n\
                 tmpfs /run tmpfs rw 0 0\n";
        let d = drives_in(m);
        assert_eq!(d.len(), 2);
        assert_eq!(d[0].kind, Kind::Usb);
        assert_eq!(d[0].label, "KINGSTON");
        assert_eq!(d[1].kind, Kind::Sd);
        assert_eq!(d[1].path, PathBuf::from("/media/SD CARD"));
    }
}
