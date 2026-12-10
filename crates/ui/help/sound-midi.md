# MIDI out sound
lead: This sound plays another instrument over MIDI instead of a plugin: a hardware synth, another keyboard, anything on MIDI OUT or USB. It is a sound like any other: zone, transpose, touch, mute and scenes all work.

## Sends to
area: 444 170 812 74
hands: WHEEL
The device it plays. ◀ ▶ or the wheel picks another. A device that is not plugged in says so, and the sound stays quiet until it is.

## Lets through
area: 444 280 812 58
What goes from your keys to the instrument: notes, sustain, bend, mod wheel, aftertouch, expression, other controllers. [LEVEL CC7] sends the sound's fader as CC 7. Program changes from the keys never pass: the sound sends its own.

## Program and bank
area: 444 362 812 160
hands: Q1 | Q2 | Q3 | Q4
Channel, program, bank MSB and LSB, sent when the step comes up. – sends none. The Q-Links turn them too.

## Learned controls
area: 444 540 812 50
hands: REC
LEARN CC (or REC), then move knobs on the instrument: the step keeps the last value of each and sends it every time the step comes up. They go out only when they change.
