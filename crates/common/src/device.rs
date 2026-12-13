// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Which MPC this is, and where its control surface sits among the sound cards.
//!
//! Live OS is built and tested on the MPC Key 37 G2. Other Gen 2 units (MPC One G2, Live III,
//! XL) share its processor, kernel and MPC OS, so the same build installs and starts there
//! (Ours, 2026-12-13); their control maps are not known yet (docs/OTHER-MODELS.md). This module
//! is what lets the rest degrade on them: the surface found by its name instead of the Key 37's
//! card id, USB keyboards playing the sounds on a unit without keys, and an "untested" note.

/// Where Linux names the board. Seen 2026-12-09 on ours: "Akai Professional MPC Key 37 G2".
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

    /// The model Live OS is tested on (Ours: the Key 37 G2, the only one we have).
    pub fn tested(&self) -> bool {
        self.unknown() || self.raw.contains("Key 37")
    }

    /// A unit without its own keys (One, Live, XL): MIDI keyboards then play the sounds.
    pub fn keyless(&self) -> bool {
        !self.unknown() && !self.raw.contains("Key ")
    }

    /// The line the screen and the install scripts show on a model nobody has tried.
    pub fn untested_note(&self) -> Option<String> {
        (!self.tested()).then(|| {
            format!("{}: untested. Live OS is made on a Key 37 G2; buttons may do the wrong thing. Please send feedback (Settings).", self.name())
        })
    }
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
/// "MPC …" (Seen on ours: card 1, "MPC Key 37"). Ours: the other Gen 2 surfaces are assumed to
/// name themselves the same way ("MPC One", "MPC Live III"); not seen.
pub fn surface_card(cards_text: &str) -> Option<u32> {
    cards(cards_text).filter(|c| c.number > 0 && c.driver == "USB-Audio" && c.name.starts_with("MPC")).map(|c| c.number).min()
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
    // Ours: what a Live III might show (not seen).
    const LIVE3: &str = " 0 [ACVG           ]: simple-card - ACVG\n 1 [MPCLiveIII     ]: USB-Audio - MPC Live III\n 2 [mini3          ]: USB-Audio - MPK mini 3\n";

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
    fn surface_by_name() {
        assert_eq!(surface_card(KEY37), Some(1));
        assert_eq!(surface_card(LIVE3), Some(1), "an MPK is not the surface");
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
        assert_eq!(resolve("hw:M37,0,1", LIVE3), "hw:1,0,1");
        assert_eq!(resolve("hw:SURFACE,0,0", LIVE3), "hw:1,0,0");
        assert_eq!(resolve("hw:mini3,0", LIVE3), "hw:mini3,0");
        assert_eq!(resolve("hw:M37,0,1", ""), "hw:M37,0,1", "no cards: left for the open to report");
    }
}
