# Engine
lead: Where the time of each block of sound goes. Every 1.45 ms each plugin has to deliver its next block; one that is late leaves a gap in its sound, heard as a crackle on hard hits. Open it from the Mixer's Engine card or the engine warning in the header.

## Totals
area: 200 96 880 50
How long a block may take, the engine's own load, dropouts of the whole output, and the memory left.

## Cores
area: 24 188 1218 76
Plugins that share a core take turns, so their times add up. The bar is the busiest block of about the last 1.5 s, the line at the end is the time a block may take, the mark is the worst of the last minute. Past the line, something on that core came late.
try: Play the hits that crackle, then look which core went red.

## Plugin hosts
area: 12 282 1170 440
One row per plugin running, the sounds of this step first (green dot). NOW and MINUTE are its longest block against the time it may take, 99% its usual worst. LATE counts the blocks it missed: this minute, then since the start. MEMORY is what it holds, READS how often it had to read from storage this minute (a sample not in memory).

## Done
area: 1116 86 140 56
Back to where you were. The MINUTE columns start counting when the sheet opens.
