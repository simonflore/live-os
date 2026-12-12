#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
# Copyright (C) 2026 Gigmeister
"""Writes the Launcher's screen for the stock MPC app: Plugin Skins/TUI.json, Q-Links.json and the
button pictures, beside this script. The output is committed; run this only to change the screen.

  python3 plugins/launcher/skin/make_skin.py --font TitilliumWeb-Bold.ttf

The format is Akai's scripted UI (MPC Plugin SDK, docs/ui-reference.md). One tab: the plugin's
two text lines (parameters 0 and 1, their value text), four buttons (parameters 2 to 5, each a
toggle the plugin reports back to 0) and AUTOSTART (parameter 6, a real toggle: lit while Start at
power-on is on). The captions are drawn into the pictures, so nothing lies
over a button to catch its tap. No Q-Link turns a button (Q-Links.json maps none).
"""

import argparse
import json
import os

from PIL import Image, ImageDraw, ImageFont

HERE = os.path.dirname(os.path.abspath(__file__))
OUT = os.path.join(HERE, "Plugin Skins")

BG = "ff141518"
AMBER = (232, 163, 61)
RED = (229, 72, 77)
TEXT = (238, 239, 241)
PANEL = (38, 40, 45)
EDGE = (74, 77, 85)

# (parameter, caption, hint under it, fill, caption colour, edge)
BUTTONS = [
    (2, "INSTALL", "Latest release", PANEL, TEXT, EDGE),
    (3, "UPDATE", "Only if newer", PANEL, TEXT, EDGE),
    (4, "START", "Closes the MPC app", AMBER, (20, 21, 24), AMBER),
    (5, "REMOVE", "Keeps your sounds", PANEL, RED, RED),
    (6, "AUTOSTART", "Start at power-on", PANEL, TEXT, EDGE),
]
GREEN = (31, 111, 67)
BW, BH, BY, BX0, GAP = 214, 150, 290, 40, 20


def lighter(c, by=28):
    return tuple(min(255, v + by) for v in c)


def button_png(name, caption, fill, fg, edge, font):
    img = Image.new("RGBA", (BW, BH), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle([1, 1, BW - 2, BH - 2], radius=14, fill=fill, outline=edge, width=3)
    while d.textlength(caption, font=font) > BW - 28:
        font = font.font_variant(size=font.size - 2)
    box = d.textbbox((0, 0), caption, font=font)
    w, h = box[2] - box[0], box[3] - box[1]
    d.text(((BW - w) / 2 - box[0], (BH - h) / 2 - box[1]), caption, font=font, fill=fg)
    img.save(os.path.join(OUT, name), optimize=True)


def style(size, colour, weight="Regular", just="left verticallyCentred"):
    return {"version": 1, "font": {"version": 1, "name": "Titillium Web", "style": weight, "height": float(size)},
            "colour": colour, "justification": just, "case": "Original"}


def bounds(x, y, w, h, focus="No"):
    return {"version": 1, "acceptsHWFocus": focus, "showWhenDataModelInvalid": "Show", "whenVisible": "Always",
            "boundsType": "Absolute", "bounds": "%d %d %d %d" % (x, y, w, h)}


def entry(name, ctype, data, bnd):
    return {"version": 2, "componentData": {"version": 1, "name": name, "type": ctype, "data": data},
            "handle remapping": {"version": 1, "map": []}, "bounds": bnd}


def label_text(name, text, st, bnd):
    return entry(name, "Label", {"version": 1, "textStyle": st, "type": "Text", "handleName": "Invalid", "text": text}, bnd)


def label_value(name, param, st, bnd):
    return entry(name, "Label", {"version": 1, "textStyle": st, "type": "Value", "handleName": "Parameter %d" % param}, bnd)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--font", required=True, help="a bold TTF for the captions (Titillium Web Bold matches the MPC)")
    a = ap.parse_args()
    os.makedirs(OUT, exist_ok=True)
    font = ImageFont.truetype(a.font, 38)

    kids = [
        label_text("title", "LIVE OS LAUNCHER", style(28, "ffe8a33d", "Bold"), bounds(40, 20, 900, 44)),
        label_value("status", 0, style(44, "ffeeeff1", "SemiBold"), bounds(40, 82, 1200, 70)),
        label_value("detail", 1, style(30, "ffb4b6bb"), bounds(40, 158, 1200, 50)),
    ]
    for i, (param, caption, hint, fill, fg, edge) in enumerate(BUTTONS):
        x = BX0 + i * (BW + GAP)
        off, on = "btn_%s.png" % caption.lower(), "btn_%s_on.png" % caption.lower()
        button_png(off, caption, fill, fg, edge, font)
        if param == 6:
            button_png(on, caption, GREEN, TEXT, lighter(GREEN, 60), font)
        else:
            button_png(on, caption, lighter(fill), fg, lighter(edge, 60), font)
        kids.append(entry(caption.lower(), "Button",
                          {"version": 2, "onImage": on, "offImage": off, "buttonId": 1, "numButtonsInGroup": 1,
                           "handleName": "Parameter %d" % param, "gestureBehaviour": "Instant"},
                          bounds(x, BY, BW, BH)))
        kids.append(label_text(caption.lower() + " hint", hint, style(22, "ff8a8d94", "Regular", "horizontallyCentred verticallyCentred"),
                               bounds(x, BY + BH + 8, BW, 32)))
    kids.append(label_text("footer", "Restart the MPC to come back to the MPC app at any time.", style(24, "ff8a8d94"),
                           bounds(40, 560, 1200, 40)))

    root = {"version": 2, "actions": [],
            "backgroundData": {"version": 1, "focussed": {"version": 1, "colour": BG, "image": ""},
                               "unfocussed": {"version": 1, "colour": BG, "image": ""}},
            "ignoreMousePresses": False, "disableCoarseDataWheel": False, "componentsData": kids}
    tui = {"pageData": {"version": 1,
                        "componentDefinitions": {"version": 2, "importFiles": [], "localComponentDefinitions": []},
                        "info": {"version": 1, "type": "CompleteDescription"},
                        "tabs": [{"version": 1, "tabName": "LIVE OS", "fnKeyIndex": 0, "fnKeySubIndex": 0,
                                  "componentDefinition": root, "qlinkBoundsData": []}]}}
    none = {"Q-Link %d" % n: -1 for n in range(1, 17)}
    qlinks = {"version": 4, "info": {"version": 1, "type": "CompleteDescription"},
              "Screen Mode Q-Links": {"version": 4, "map": [{"Tab": 1, "SubTab": 1, "Bank Direction": "Column", "Q-Links": none}]},
              # Parameter 0 is a text line: turning a knob on it does nothing.
              "Program Mode Q-Links": {"Q-Link %d" % n: 0 for n in range(1, 17)}}
    with open(os.path.join(OUT, "TUI.json"), "w") as f:
        json.dump(tui, f, indent=1)
        f.write("\n")
    with open(os.path.join(OUT, "Q-Links.json"), "w") as f:
        json.dump(qlinks, f, indent=1)
        f.write("\n")
    print("wrote", OUT)


if __name__ == "__main__":
    main()
