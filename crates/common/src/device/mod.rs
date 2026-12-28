// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Which MPC this is, what it has (its device profile), and where its control surface sits
//! among the sound cards.
//!
//! Live OS is built and tested on the MPC Key 37 G2. Other Gen 2 units (MPC One G2, Live III,
//! XL) share its processor, kernel and MPC OS, so the same build installs and starts there
//! (Ours, 2026-12-13). What differs per model is data in a `Profile` (`profile.rs`), one file
//! per model in `models/`: the control map, keys or none, cores, outputs, screen. Code outside
//! this module asks the profile, never the model's name (docs/DEVICES.md).

pub mod controls;
pub mod models;
pub mod profile;

pub use controls::{Button, Port};
pub use profile::{Audio, CpuPlan, Profile, Screen, Status, SurfaceMap};

/// Picks a profile by its id instead of the device tree (`LIVEOS_DEVICE=one-g2`): to try a
/// model's map in the simulator or on a unit whose device tree text no profile matches yet.
pub const DEVICE_ENV: &str = "LIVEOS_DEVICE";

impl Profile {
    /// This unit's profile, looked up once: `LIVEOS_DEVICE` if set to a known id, else by the
    /// device tree. Off the MPC (a Mac, a test) the Key 37 G2's.
    pub fn here() -> &'static Profile {
        static HERE: std::sync::OnceLock<&'static Profile> = std::sync::OnceLock::new();
        HERE.get_or_init(|| {
            let forced = std::env::var(DEVICE_ENV).ok().filter(|id| !id.is_empty()).and_then(|id| {
                let p = Profile::by_id(&id);
                if p.is_none() {
                    eprintln!("{DEVICE_ENV}={id}: no such device profile; going by the device tree");
                }
                p
            });
            forced.unwrap_or_else(|| Model::read().profile())
        })
    }

    /// The line the screen and the logs show on a model whose profile nobody has checked on a
    /// unit: this unit's (`here`), named as the device tree names it when that is known.
    pub fn untested_note_here() -> Option<String> {
        let p = Profile::here();
        (!p.tested()).then(|| {
            // A guessed profile ("other") is named as the unit names itself.
            let model = Model::read();
            let guessed = std::ptr::eq(p, &models::OTHER) || std::ptr::eq(p, &models::OTHER_WITH_KEYS);
            untested_note(if guessed && !model.unknown() { model.name() } else { p.name })
        })
    }

    /// The profile with this `id`.
    pub fn by_id(id: &str) -> Option<&'static Profile> {
        models::ALL.iter().copied().chain([&models::OTHER, &models::OTHER_WITH_KEYS]).find(|p| p.id == id)
    }
}

/// Where Linux names the board. Seen 2026-12-14 on ours: "Akai Professional MPC Key 37 (Gen 2)".
pub const MODEL_FILE: &str = "/proc/device-tree/model";

/// The card name in a device (`hw:SURFACE,0,1`) that stands for the MPC's own control surface,
/// whatever its card id is on this model.
pub const SURFACE: &str = "SURFACE";

/// The card id the Key 37 G2's surface has (Seen 2026-12-07), which older live.conf files name.
const KEY37_ID: &str = "M37";

/// The unit's model, as the device tree names it. Empty when there is none (a Mac, a test).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Model {
    pub raw: String,
}

impl Model {
    /// This unit's model; empty off the MPC.
    pub fn read() -> Model {
        Model::from_tree(&std::fs::read_to_string(MODEL_FILE).unwrap_or_default())
    }

    /// From the device tree's text (NUL-terminated there).
    pub fn from_tree(text: &str) -> Model {
        Model { raw: text.trim_end_matches(['\0', '\n']).trim().to_string() }
    }

    /// "MPC Live III": without the maker. Empty off the MPC.
    pub fn name(&self) -> &str {
        let s = self.raw.as_str();
        s.strip_prefix("Akai Professional ").or_else(|| s.strip_prefix("Akai Pro ")).or_else(|| s.strip_prefix("Akai ")).unwrap_or(s)
    }

    /// Off the MPC: a Mac, the simulator, a test. Everything behaves as on the Key 37 then.
    pub fn unknown(&self) -> bool {
        self.raw.is_empty()
    }

    /// This model's profile: the first in `models::ALL` that matches, else a guess (`OTHER`,
    /// or `OTHER_WITH_KEYS` for a "Key" model). Off the MPC, the Key 37 G2's.
    pub fn profile(&self) -> &'static Profile {
        if self.unknown() {
            return &models::key37_g2::PROFILE;
        }
        let guess = if self.raw.contains("Key ") { &models::OTHER_WITH_KEYS } else { &models::OTHER };
        models::ALL.iter().copied().find(|p| p.matches(&self.raw)).unwrap_or(guess)
    }

    /// A model whose profile was checked on a unit (Ours: the Key 37 G2, the only one we have).
    pub fn tested(&self) -> bool {
        self.profile().tested()
    }

    /// A unit without its own keys (One, Live, XL): MIDI keyboards then play the sounds.
    pub fn keyless(&self) -> bool {
        self.profile().keys.is_none()
    }

    /// The line the screen and the install scripts show on a model nobody has tried.
    pub fn untested_note(&self) -> Option<String> {
        (!self.tested()).then(|| untested_note(self.name()))
    }
}

fn untested_note(name: &str) -> String {
    format!("{name}: untested. Live OS is made on a Key 37 G2; buttons may do the wrong thing. Please send feedback (Settings).")
}

/// One line of `/proc/asound/cards` that starts a card: " 1 [M37            ]: USB-Audio - MPC Key 37".
struct Card<'a> {
    number: u32,
    id: &'a str,
    driver: &'a str,
    name: &'a str,
}

fn cards(text: &str) -> impl Iterator<Item = Card<'_>> {
    text.lines().filter_map(|l| {
        let (num, rest) = l.trim_start().split_once(' ')?;
        let number = num.parse().ok()?;
        let rest = rest.trim_start().strip_prefix('[')?;
        let (id, rest) = rest.split_once(']')?;
        let rest = rest.trim_start().strip_prefix(':')?;
        let (driver, name) = rest.split_once(" - ")?;
        Some(Card { number, id: id.trim(), driver: driver.trim(), name: name.trim() })
    })
}

/// The MPC's own control surface among `/proc/asound/cards`: the first USB-Audio card named
/// "MPC …" (Seen on ours: card 1, "MPC Key 37"; its card 0 is the codec, not a USB card). Reported
/// 2026-12-21: on a Live III it is card 0, "MPC LIVE III", which is the codec too.
pub fn surface_card(cards_text: &str) -> Option<u32> {
    cards(cards_text).filter(|c| c.driver == "USB-Audio" && c.name.starts_with("MPC")).map(|c| c.number).min()
}

/// `dev` with the surface's card put in: `hw:SURFACE,0,1` becomes `hw:1,0,1`, and so does the
/// Key 37's `hw:M37,0,1` on a model whose surface has another id. Anything else is unchanged,
/// as is everything when no surface is found (opening it then says what is missing).
pub fn resolve(dev: &str, cards_text: &str) -> String {
    let Some(rest) = dev.strip_prefix("hw:") else { return dev.to_string() };
    let (card, tail) = rest.split_once(',').map_or((rest, None), |(c, t)| (c, Some(t)));
    let present = cards(cards_text).any(|c| c.id == card);
    let stands_for_surface = card == SURFACE || (card == KEY37_ID && !present);
    match (stands_for_surface, surface_card(cards_text)) {
        (true, Some(n)) => match tail {
            Some(t) => format!("hw:{n},{t}"),
            None => format!("hw:{n}"),
        },
        _ => dev.to_string(),
    }
}

/// `resolve` against this unit's `/proc/asound/cards`.
pub fn resolve_here(dev: &str) -> String {
    resolve(dev, &std::fs::read_to_string("/proc/asound/cards").unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    // Seen 2026-12-10 on the Key 37 G2 (trimmed).
    const KEY37: &str = " 0 [ACVR2          ]: simple-card - ACVR2\n                      ACVR2\n 1 [M37            ]: USB-Audio - MPC Key 37\n                      Akai Pro MPC Key 37 at usb-xhci-hcd.0.auto-1, full speed\n 3 [UAC2Gadget     ]: UAC2_Gadget - UAC2_Gadget\n                      UAC2_Gadget 0\n";
    // Reported 2026-12-21 by an owner: the sound and the surface are one card, 0 (the ids are ours).
    const LIVE3: &str = " 0 [III            ]: USB-Audio - MPC LIVE III\n                      Akai Professional MPC LIVE III at usb-xhci-hcd.0.auto-1, high speed\n 1 [fmidi          ]: MIDI Gadget - f_midi\n 2 [mini3          ]: USB-Audio - MPK mini 3\n";

    #[test]
    fn models() {
        let k = Model::from_tree("Akai Professional MPC Key 37 G2\0");
        assert_eq!(k.name(), "MPC Key 37 G2");
        assert!(k.tested() && !k.keyless() && k.untested_note().is_none());
        let l = Model::from_tree("Akai Professional MPC Live III\0");
        assert!(!l.tested() && l.keyless());
        assert!(l.untested_note().unwrap().starts_with("MPC Live III: untested"));
        let none = Model::from_tree("");
        assert!(none.unknown() && none.tested() && !none.keyless(), "a Mac behaves as the Key 37");
    }

    #[test]
    fn models_find_their_profile() {
        let p = |t: &str| Model::from_tree(t).profile().id;
        assert_eq!(p("Akai Professional MPC Key 37 G2\0"), "key37-g2");
        assert_eq!(p("Akai Professional MPC Key 37 (Gen 2)\0"), "key37-g2", "as our unit names itself");
        assert_eq!(p(""), "key37-g2", "off the MPC");
        assert_eq!(p("Akai Professional MPC Live III\0"), "live3");
        assert_eq!(p("Akai Professional MPC One G2"), "one-g2");
        assert_eq!(p("Akai Professional MPC XL"), "xl");
        assert_eq!(p("Akai Professional MPC Force G2"), "other");
        assert_eq!(p("Akai Professional MPC Key 61 G2"), "other-keys");
        let k61 = Model::from_tree("Akai Professional MPC Key 61 G2");
        assert!(!k61.tested() && !k61.keyless(), "an unknown model with keys keeps its keybed");
    }

    #[test]
    fn every_profile_is_sound() {
        let all = models::ALL.iter().copied().chain([&models::OTHER, &models::OTHER_WITH_KEYS]);
        let bad: Vec<String> = all.flat_map(|p| p.problems()).collect();
        assert!(bad.is_empty(), "{bad:#?}");
        let mut ids: Vec<&str> = models::ALL.iter().map(|p| p.id).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), models::ALL.len(), "ids are unique");
    }

    #[test]
    fn no_profile_shadows_another() {
        // Each profile's own match texts find that profile, not one listed before it.
        for p in models::ALL {
            for m in p.matches {
                assert_eq!(Model::from_tree(&format!("Akai Professional {m}")).profile().id, p.id, "'{m}'");
            }
        }
    }

    #[test]
    fn problems_catches_a_broken_profile() {
        use crate::device::models::key37_g2;
        static S: SurfaceMap = SurfaceMap { buttons: &[(Button::Shift, 49), (Button::Plus, 49)], qlink_cc: 99, ..key37_g2::SURFACE };
        static C: CpuPlan = CpuPlan { hosts: &[4, 7], ..key37_g2::RK3588S };
        let p = Profile { surface: &S, cpus: &C, keys: None, status: Status::Untested, todo: &[], ..models::key37_g2::PROFILE_CONST };
        let bad = p.problems().join("\n");
        for want in ["note 49 is two buttons", "Q-Link and wheel CCs", "core 7", "keys and the surface", "todo"] {
            assert!(bad.contains(want), "{want}: {bad}");
        }
    }

    #[test]
    fn problems_holds_profiles_to_what_the_core_can_play() {
        use crate::device::models::key37_g2;
        static S: SurfaceMap = SurfaceMap { qlinks: 16, pads_channel: 0, keybed_channel: None, ..key37_g2::SURFACE };
        let p = Profile { surface: &S, keys: None, ..models::key37_g2::PROFILE_CONST };
        let bad = p.problems().join("\n");
        assert!(bad.contains("1 to 4 Q-Links") && bad.contains("own channel"), "{bad}");
        static T: [(Button, u8); 2] = [(Button::Shift, 1), (Button::Shift, 2)];
        static U: SurfaceMap = SurfaceMap { buttons: &T, ..key37_g2::SURFACE };
        let p = Profile { surface: &U, ..models::key37_g2::PROFILE_CONST };
        assert_eq!(p.problems(), vec!["key37-g2: Shift is mapped twice".to_string()], "said once");
    }

    #[test]
    fn by_id_and_the_key37_is_the_default() {
        assert_eq!(Profile::by_id("live3").map(|p| p.name), Some("MPC Live III"));
        assert!(Profile::by_id("nope").is_none());
        assert_eq!(Model::default().profile().id, "key37-g2");
    }

    #[test]
    fn surface_by_name() {
        assert_eq!(surface_card(KEY37), Some(1));
        assert_eq!(surface_card(LIVE3), Some(0), "an MPK is not the surface");
        assert_eq!(surface_card(" 0 [ACVR2 ]: simple-card - ACVR2\n"), None);
    }

    #[test]
    fn resolve_keeps_the_key37_as_it_was() {
        assert_eq!(resolve("hw:M37,0,1", KEY37), "hw:M37,0,1");
        assert_eq!(resolve("hw:SURFACE,0,2", KEY37), "hw:1,0,2");
        assert_eq!(resolve("hw:0,0", KEY37), "hw:0,0");
    }

    #[test]
    fn resolve_finds_another_models_surface() {
        assert_eq!(resolve("hw:M37,0,1", LIVE3), "hw:0,0,1");
        assert_eq!(resolve("hw:SURFACE,0,0", LIVE3), "hw:0,0,0");
        assert_eq!(resolve("hw:mini3,0", LIVE3), "hw:mini3,0");
        assert_eq!(resolve("hw:M37,0,1", ""), "hw:M37,0,1", "no cards: left for the open to report");
    }
}
