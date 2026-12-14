# Samples: pads
lead: Every pad of the song and how it plays: when it starts, how a loop keeps the tempo, a MIDI message instead of a sample, and what follows it.
covers: footer

## The pads
area: 28 198 424 420
hands: PADS | PAD BANK A-D
The song's pads, bank by bank, as on the MPC. Tap a pad, or hit it, to see its settings. A playing pad is lit; a pad waiting for its beat or bar blinks. A bar under a pad's name: the step has its own pad there, over the song's.

## The picked pad
area: 476 198 776 64
What is on it, and whether it is the song's or this step's. [CLEAR] empties it. An empty pad takes a sample (from SEND) or a MIDI message.

## How it plays
area: 476 274 776 208
STARTS: at once, or on the next beat, bar or two bars, so pads stay in time. A loop's TEMPO: its own, Repitch (the pitch moves with it) or Warp (stretched to the song's tempo, the pitch stays). LENGTH: the bars it fills. LEVEL: its volume. PRESS AGAIN: a second hit stops it, or starts it over. − and + step a setting.
try: Put a drum loop on a pad, set it to start on the next bar, and hit it while the song plays.

## What follows
area: 476 482 776 208
THEN is what plays when the pad has played, at its end or after some bars: the next pad, the first pad again, a pad you pick, or the song's next step. Stop with a WHEN stops a playing pad after those bars. A MIDI pad's rows say what it sends, and to which device.
