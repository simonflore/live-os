// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Gigmeister
//! The hardware shortcut guide: every MPC button, knob and pedal by what it is for
//! (docs/help.md). One source, `crates/ui/help/hardware.md`, gives both the Settings window
//! (SHORTCUTS) and the website's `site/shortcuts.html`, and the help_coverage test holds it to
//! `buttons.md` and the engine's combos. The format:
//!
//! ```text
//! # Hardware shortcuts               the guide's title
//! lead: One paragraph, shown first.
//!
//! ## On stage                        a group
//! [SHIFT] + [+] | Next song.         key caps in brackets, words between them as they are, | the text
//! ```

use slint::{ModelRc, SharedString, VecModel};

/// The guide's words, compiled in.
pub const SOURCE: &str = include_str!("../help/hardware.md");

/// A part of a row's keys: a printed key cap, or the words between caps ("+", "held").
#[derive(Debug, Clone, PartialEq)]
pub struct Part {
    pub text: String,
    pub cap: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub keys: Vec<Part>,
    pub text: String,
}

impl Row {
    /// The key caps of the row, in order.
    pub fn caps(&self) -> impl Iterator<Item = &str> {
        self.keys.iter().filter(|p| p.cap).map(|p| p.text.as_str())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub title: String,
    pub rows: Vec<Row>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Guide {
    pub title: String,
    pub lead: String,
    pub groups: Vec<Group>,
}

/// Reads the guide. Errors name the line.
pub fn parse(src: &str) -> Result<Guide, String> {
    let mut g = Guide::default();
    for (i, raw) in src.lines().enumerate() {
        let n = i + 1;
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(t) = line.strip_prefix("## ") {
            g.groups.push(Group { title: t.trim().to_string(), rows: Vec::new() });
        } else if let Some(t) = line.strip_prefix("# ") {
            g.title = t.trim().to_string();
        } else if let Some(t) = line.strip_prefix("lead:") {
            g.lead = t.trim().to_string();
        } else {
            let group = g.groups.last_mut().ok_or_else(|| format!("line {n}: a row before the first ## group"))?;
            let (keys, text) = line.split_once(" | ").ok_or_else(|| format!("line {n}: keys | text"))?;
            let keys = keys_of(keys).map_err(|e| format!("line {n}: {e}"))?;
            if !keys.iter().any(|p| p.cap) {
                return Err(format!("line {n}: no [KEY] in the keys"));
            }
            group.rows.push(Row { keys, text: text.trim().to_string() });
        }
    }
    if g.title.is_empty() {
        return Err("no # title".into());
    }
    Ok(g)
}

fn keys_of(s: &str) -> Result<Vec<Part>, String> {
    let mut out = Vec::new();
    let mut rest = s.trim();
    while !rest.is_empty() {
        if let Some(r) = rest.strip_prefix('[') {
            let end = r.find(']').ok_or("an unclosed [")?;
            out.push(Part { text: r[..end].to_string(), cap: true });
            rest = r[end + 1..].trim_start();
        } else {
            let end = rest.find('[').unwrap_or(rest.len());
            out.push(Part { text: rest[..end].trim().to_string(), cap: false });
            rest = rest[end..].trim_start();
        }
    }
    Ok(out)
}

/// The guide of this build.
pub fn guide() -> Guide {
    parse(SOURCE).unwrap_or_else(|e| Guide { title: "Hardware shortcuts".into(), lead: format!("The guide does not read: {e}"), groups: Vec::new() })
}

/// Puts the guide on the app's Settings window.
pub fn fill(app: &crate::App) {
    let g = guide();
    let groups: Vec<crate::ShortcutGroup> = g
        .groups
        .iter()
        .map(|grp| crate::ShortcutGroup {
            title: SharedString::from(grp.title.as_str()),
            rows: ModelRc::new(VecModel::from(
                grp.rows
                    .iter()
                    .map(|r| crate::ShortcutRow {
                        keys: ModelRc::new(VecModel::from(r.keys.iter().map(|p| crate::ShortcutPart { text: SharedString::from(p.text.as_str()), cap: p.cap }).collect::<Vec<_>>())),
                        text: SharedString::from(r.text.as_str()),
                    })
                    .collect::<Vec<_>>(),
            )),
        })
        .collect();
    app.set_shortcuts(ModelRc::new(VecModel::from(groups)));
    app.set_shortcuts_lead(SharedString::from(g.lead.as_str()));
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').to_string()
}

/// The website's page (`site/shortcuts.html`), made from the same source. The help_coverage test
/// fails when the file in the repository is not this; `SHORTCUTS_WRITE=1` writes it.
pub fn html(g: &Guide) -> String {
    let mut s = String::new();
    s.push_str(HEAD);
    s.push_str(&format!("<header class=\"band\"><div class=\"in\">\n<p class=\"back\"><a href=\"/\">← Live OS for MPC</a></p>\n<h1>{}</h1>\n<p class=\"lead\">{}</p>\n", esc(&g.title), esc(&g.lead)));
    s.push_str("<nav aria-label=\"Groups\">");
    for grp in &g.groups {
        s.push_str(&format!("<a href=\"#{}\">{}</a>", slug(&grp.title), esc(&grp.title)));
    }
    s.push_str("</nav>\n</div></header>\n<main class=\"band\"><div class=\"in grid\">\n");
    for grp in &g.groups {
        s.push_str(&format!("<section id=\"{}\">\n<h2>{}</h2>\n<table>\n", slug(&grp.title), esc(&grp.title)));
        for r in &grp.rows {
            s.push_str("<tr><th scope=\"row\">");
            for (i, p) in r.keys.iter().enumerate() {
                if i > 0 {
                    s.push(' ');
                }
                if p.cap {
                    s.push_str(&format!("<kbd>{}</kbd>", esc(&p.text)));
                } else {
                    s.push_str(&format!("<span>{}</span>", esc(&p.text)));
                }
            }
            s.push_str(&format!("</th><td>{}</td></tr>\n", esc(&r.text)));
        }
        s.push_str("</table>\n</section>\n");
    }
    s.push_str("</div></main>\n<footer class=\"band\"><div class=\"in\"><p>Also in Live OS: Settings, SHORTCUTS. Made from the same file as the app's guide, so the two say the same.</p></div></footer>\n</body></html>\n");
    s
}

const HEAD: &str = r#"<!DOCTYPE html>
<html lang="en"><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>Hardware shortcuts · Live OS for MPC</title>
<meta name="description" content="Every MPC button, knob and pedal in Live OS, by what you want to do.">
<link rel="icon" href="data:image/svg+xml,%3Csvg xmlns=%22http://www.w3.org/2000/svg%22 viewBox=%220 0 32 32%22%3E%3Crect width=%2232%22 height=%2232%22 rx=%224%22 fill=%22%23141518%22/%3E%3Ccircle cx=%2216%22 cy=%2216%22 r=%227%22 fill=%22%23ff6a13%22/%3E%3C/svg%3E">
<link rel="preconnect" href="https://fonts.googleapis.com">
<link rel="preconnect" href="https://fonts.gstatic.com" crossorigin>
<link href="https://fonts.googleapis.com/css2?family=Barlow+Semi+Condensed:wght@400;500;600;700&display=swap" rel="stylesheet">
<style>
/* Made by crates/ui/src/shortcuts.rs from crates/ui/help/hardware.md: change those, not this file. */
:root{color-scheme:light dark;--bg:light-dark(#e9e7e3,#0c0c0d);--panel:light-dark(#f6f5f2,#151517);--line:light-dark(#cfccc6,#2a2a2e);--ink:light-dark(#141416,#ececee);--mute:light-dark(#5b5b62,#9a9aa2);--now:#ff6a13;--edit:light-dark(#0b84c6,#2fb8ff)}
*{box-sizing:border-box;min-width:0}
body{margin:0;background:var(--bg);color:var(--ink);font:17px/1.5 "Barlow Semi Condensed",system-ui,sans-serif}
.band{padding:clamp(20px,3vw,44px) max(5vw,16px)}
.in{max-width:1240px;margin:0 auto}
h1{font-size:clamp(34px,5vw,50px);line-height:1.05;margin:0 0 12px;font-weight:700}
h2{font-size:22px;margin:0 0 6px;font-weight:600;color:var(--now)}
.lead{font-size:20px;color:var(--mute);max-width:68ch;margin:0 0 16px}
.back a,footer a{color:var(--ink)}
nav{display:flex;flex-wrap:wrap;gap:4px}
nav a{color:var(--ink);text-decoration:none;padding:8px 12px;border:1px solid var(--line);border-radius:3px;background:var(--panel);font-weight:500;font-size:16px}
nav a:hover,nav a:focus-visible{outline:2px solid var(--edit);outline-offset:-2px}
main .in{padding-top:0}
.grid{display:grid;grid-template-columns:repeat(auto-fit,minmax(min(100%,520px),1fr));gap:16px}
section{background:var(--panel);border:1px solid var(--line);border-radius:3px;padding:14px 16px;break-inside:avoid}
table{width:100%;border-collapse:collapse;font-size:16px}
th,td{text-align:left;padding:7px 4px;border-top:1px solid var(--line);vertical-align:top;font-weight:400}
th{width:46%;color:var(--mute)}
kbd{display:inline-block;font:600 14px/1 "Barlow Semi Condensed",system-ui,sans-serif;letter-spacing:.5px;padding:4px 7px;margin:1px 0;border:1px solid var(--line);border-bottom-width:2px;border-radius:3px;background:var(--bg);color:var(--ink);white-space:nowrap}
th span{font-size:15px}
footer{color:var(--mute);font-size:15px}
@media(max-width:560px){th,td{display:block;width:auto;border:0;padding:2px 0}tr{display:block;border-top:1px solid var(--line);padding:6px 0}}
@media print{:root{color-scheme:light}body{font-size:12px;background:#fff}nav,.back,footer{display:none}.band{padding:8px 0}.grid{display:block;columns:2;column-gap:16px}section{margin:0 0 10px;padding:6px 8px}table{font-size:11px}th,td{padding:3px 2px}kbd{font-size:10px;padding:2px 4px}h1{font-size:24px}.lead{font-size:13px}h2{font-size:15px}}
</style>
</head><body>
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_caps_and_words() {
        let g = parse("# T\nlead: L\n\n## G\n[SHIFT] + [MENU] held 2 s | Out.\n[OCT −] / [OCT +] | Octave.").unwrap();
        let r = &g.groups[0].rows[0];
        assert_eq!(r.caps().collect::<Vec<_>>(), ["SHIFT", "MENU"]);
        assert_eq!(r.keys[1], Part { text: "+".into(), cap: false });
        assert_eq!(r.keys[3], Part { text: "held 2 s".into(), cap: false });
        assert_eq!(g.groups[0].rows[1].caps().collect::<Vec<_>>(), ["OCT −", "OCT +"]);
        assert_eq!(r.text, "Out.");
    }

    #[test]
    fn a_plus_cap_is_a_key_not_a_join() {
        let g = parse("# T\n## G\n[SHIFT] + [+] | Next song.").unwrap();
        assert_eq!(g.groups[0].rows[0].caps().collect::<Vec<_>>(), ["SHIFT", "+"]);
    }

    #[test]
    fn bad_rows_name_the_line() {
        assert!(parse("# T\n## G\nno bar").unwrap_err().starts_with("line 3"));
        assert!(parse("# T\n## G\nwords | x").unwrap_err().contains("no [KEY]"));
        assert!(parse("# T\n[A] | x").unwrap_err().contains("before the first"));
    }

    #[test]
    fn the_page_escapes_and_links_groups() {
        let g = parse("# T\nlead: <b>\n## On stage\n[+] | a & b").unwrap();
        let h = html(&g);
        assert!(h.contains("&lt;b&gt;") && h.contains("a &amp; b") && h.contains("href=\"#on-stage\"") && h.contains("<kbd>+</kbd>"));
    }
}
