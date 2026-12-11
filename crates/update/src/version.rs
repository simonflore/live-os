// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! Release versions: `MAJOR.MINOR.PATCH`, as the tags `vMAJOR.MINOR.PATCH` name them. Anything else
//! (a package made by hand is `<date>-<commit>`, a developer's unit has no VERSION at all) is not a
//! release, and such a unit never updates itself: it would replace a build somebody made on purpose.

/// The numbers of a release version, or `None` for anything else.
pub fn parse(v: &str) -> Option<[u64; 3]> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let mut out = [0u64; 3];
    let mut parts = v.split('.');
    for n in out.iter_mut() {
        let p = parts.next()?;
        if p.is_empty() || p.len() > 9 || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        *n = p.parse().ok()?;
    }
    parts.next().is_none().then_some(out)
}

/// `a` is a release newer than the release `b`.
pub fn newer(a: &str, b: &str) -> bool {
    matches!((parse(a), parse(b)), (Some(a), Some(b)) if a > b)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn releases_parse_and_the_rest_does_not() {
        assert_eq!(parse("0.1.0"), Some([0, 1, 0]));
        assert_eq!(parse("v1.20.3\n"), Some([1, 20, 3]));
        for v in ["", "0.1", "0.1.0.1", "20261211-996ad8f", "0.2.0-rc1", "1..2", "a.b.c", "-1.0.0", "1.0.0 beta"] {
            assert_eq!(parse(v), None, "{v:?}");
        }
    }

    #[test]
    fn newer_compares_numbers_not_text() {
        assert!(newer("0.10.0", "0.9.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(newer("0.1.1", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.2.0"));
        // A unit that is not on a release is never offered one.
        assert!(!newer("0.2.0", "20261211-996ad8f"));
        assert!(!newer("0.2.0", ""));
        assert!(!newer("0.2.0-rc1", "0.1.0"));
    }
}
