# MPC buttons
lead: What each button on the MPC does in Live OS. Shown when a button is pressed while help is open. A topic's title is the button's name in engine::controls::Button.

## Shift
label: SHIFT
Hold it with another button for that button's second job. Held with MENU for 2 s: back to the stock MPC app. Held with STOP for 2 s: safe mode (one trusted piano on the keys).
when sound: Hold it with another button for that button's second job. Hold SHIFT and touch a Q-Link without turning it: that parameter goes onto the Perform page. Hold SHIFT and turn a Q-Link for the finest steps.

## Plus
label: +
Next step. On the last step of a song, the first step of the next song. The MPC's own footswitch does the same. It acts even while help is open, so the set never waits.
when trying: The next preset, on this step. It acts even while help is open.
shift: on to the next song.

## Minus
label: −
Back one step in the song. On the first step, the song before.
when trying: The preset before, on this step.
shift: back to the song before.

## PlayStart
label: PLAY START
Back to the first step of this song, and the song's tempo starts again from the top (the arp and the MIDI clock follow it). In a song with parts, they start from bar 1, after the count-in in a Grid song.
when samples-chop: Plays the selected slice.
when samples-clean: Plays the sample.

## Stop
label: STOP
Panic: every sound and every MIDI out note stops at once. While parts play, it stops them at the next bar (twice: at once). It still acts while help is open.
shift: held 2 s, safe mode.
when samples-chop: Stops the slice playing.
when samples-clean: Stops the sample playing.

## Erase
label: ERASE
Panic, here and on every MIDI out: all notes off, sustain off, and the arp, the song's parts and samples stop at once. It acts even while help is open.

## Main
label: MAIN
The Perform page: what plays now and what comes next.

## Sounds
label: SOUNDS
The Sound page: the sounds of this step, to pick and shape.

## NextSeq
label: NEXT SEQ
The Setlist page: the whole running order. Tap a song to go there.
shift: a Jam. A blank song goes in right after this one, with the sounds you are playing, and the set goes there. NEXT then goes on to the planned song.
when perform-parts: Held while the parts play: vamp. The bar just played repeats until you let go, then the parts go on. A tap still opens the Setlist.

## Browser
label: BROWSER
Add a sound to this step: the instrument picker opens.

## Menu
label: MENU
Settings, again to close them. Saving, the screen, the set and the limiter, with Pedals, Audio, MIDI devices, Features and System one tap further.
shift: held 2 s, back to the stock MPC app (the MPC app starts, Live OS stops).

## Mixer
label: MIXER
The Mixer, over any page; again to close it.

## TrackEdit
label: TRACK EDIT
Touch for the selected sound: its velocity curve and range, who plays it (MPC keys, a MIDI channel, the aux keyboard), expression, sustain, split fade and song key.

## QLink
label: Q-LINK
The selected sound's quick page on the Sound page: the four parameters you put there with QUICK.

## OctDown
label: OCT −
The whole keybed an octave down.
shift: only the selected sound, an octave down.

## OctUp
label: OCT +
The whole keybed an octave up.
shift: only the selected sound, an octave up.

## KeyRanges
label: KEY RANGES
Learn the selected sound's zone: press it, then play the lowest and then the highest key the sound should play.

## TrackMute
label: TRACK MUTE
Mutes the selected sound, or unmutes it. On scene II it changes scene II only.
when perform-parts: Held, the pads are the parts pads: 1-8 mute or unmute a part, 9-12 recall variations A-D (SHIFT to keep the mutes as one), 13 plays the fill while held, 14-16 go to the previous section, this one again, the next. A tap mutes the sound, on release.

## Copy
label: COPY
Gives this step its own copy of the sounds it plays, to change for this step only (the same as Make own on the screen).

## WheelPush
label: WHEEL PUSH
Saves the song now.
when samples-chop: Snaps the slice edge to the nearest zero crossing.
when samples-clean: Snaps to the nearest zero crossing.
when trying: Adds the preset playing to the song (Add to song).

## FullLevel
label: FULL LEVEL
The selected sound's touch curve: Soft, Normal, Hard, round again.

## Rec
label: REC
Learn CC: move a knob or fader on a MIDI controller and it takes the parameter you touch next. On a MIDI out sound, it learns the instrument's controls for this step.

## SampleEdit
label: SAMPLE EDIT
Opens the selected sound's board of pedals on the Sound page, starting its FX rack if it has none yet.

## TapTempo
label: TAP TEMPO
Tap the tempo: from the third tap it sets this song's tempo (it shows in amber as TAP). A pause of 2 s starts over. The arp, delays and the MIDI clock follow it.

## TcOnOff
label: TC ON/OFF
Scene I and II of this step: switches to the other scene. Lit on scene II. Needs a step with a second scene (ADD SCENE II on the Sound page).

## NoteRepeat
label: NOTE REPEAT
Every rotary speaker (organs, Leslie effects), slow or fast, on any page. Lit while fast.

## Arp
label: ARP
Tap: the step's arp on or off (on a step without one, the selected sound gets one). Hold and turn the Q-Links: rate, gate, octaves, fill.
shift: with ARP held, Q-Link 4 turns swing.

## Latch
label: LATCH
The step's arps keep playing after you let go of the keys. A new chord takes over once all keys are up.

## BankA
label: BANK A
On the Sound page: the first eight sections of the sound on pads 9-16. While the pads play notes: pad bank A, the next 16 pads.
shift: while the pads play notes, pad bank E.

## BankB
label: BANK B
On the Sound page: sections 9-16 on pads 9-16, when the sound has more than eight. While the pads play notes: pad bank B, the next 16 pads.
shift: while the pads play notes, pad bank F.

## BankC
label: BANK C
On the Sound page: sections 17-24 on pads 9-16, when the sound has that many. While the pads play notes: pad bank C, the next 16 pads.
shift: while the pads play notes, pad bank G.

## BankD
label: BANK D
On the Sound page: sections 25-32 on pads 9-16, when the sound has that many. While the pads play notes: pad bank D, the next 16 pads.
shift: while the pads play notes, pad bank H.

## Automation
label: AUTOMATION
Not used by Live OS yet.

## Levels16
label: 16 LEVELS
Swaps what the MPC's own keys play: the main sounds, or the aux sounds as your aux keyboard would. Lit: the keys are on aux. Plug in a keyboard with the KEYS role and the keys go to aux by themselves.
shift: the pads play notes, as Notes (Pad Perform) in MPC OS, and the PADS window opens: Chromatic, Notes, Chords or Chromatic chords, root, scale, octave. Again: the pads go back to their own jobs.
try: Press it on a step with an aux sound and play the keys.

## GridEdit
label: GRID EDIT
Not used by Live OS yet.

## Undo
label: UNDO
Not used by Live OS yet. On the sample screens, the undo key on the screen takes back the last edit.

## Arrange
label: ARRANGE
Not used by Live OS yet.

## Overdub
label: OVERDUB
Not used by Live OS yet.

## Play
label: PLAY
In a song with sequenced parts: the parts start now, from bar 1, with no count-in. Otherwise nothing yet.

## Pads
label: PADS
On stage the pads are this song's steps: tap one to jump there. They light in the colour of the kind of part (verse, chorus, bridge...), the step playing bright. SHIFT + 16 LEVELS makes the pads play the step's sounds, on every page but the Sound page, as Pad Perform in MPC OS: Chromatic, Notes, Chords or Chromatic chords, in the song's key or a root and scale of your own (the PADS window), PAD BANK A-D (SHIFT: E-H) for the next 16. The root lights in the sound's colour, a pad you hold white. Hold SHIFT and a pad does its usual job meanwhile (a step on stage). They play as the MPC's keys do, aux included, and press harder for aftertouch. On an MPC without keys they start this way.
when sound: Pads 1-8 pick the sound to shape, in its colour. Pads 9-16 pick a section of its parameters; tap the same pad again for the section's next four.
when chain: Pads 9-16 pick a unit of the chain, lit in its family's colour.
when sound-arp: The pads edit the lane of the arp: tap a step for a note, again for a rest or a tie.
when samples: The pads play the slices.
when play: Pads 1-8 pick a sound (its row opens), pads 9-16 turn sounds 1-8 on or off.
when perform-parts: Hold TRACK MUTE and the pads are the parts pads (mutes, variations, fill, sections).

## Q-Links
label: Q-LINKS
The four knobs over the screen. On stage they turn only what you pinned to the Perform page (PERFORM on a knob of the Sound page), so a nudge never changes something you didn't choose.
when sound: The four knobs turn the four parameters shown. A careful turn moves a fraction of a step (to land on 0 dB), a normal turn a whole step; a parameter with set values (a patch number) moves one value every three ticks. SHIFT for the finest. SHIFT and a touch without turning pins the parameter to the Perform page.
when play: Q1-Q3 turn the open sound's main knobs, Q4 its level. Touching one opens that sound's row.
when chain: They turn the four knobs of the unit picked.
when s4: They turn the four knobs with the Q badges on this tab.
when samples: They turn the four values with the Q badges.
