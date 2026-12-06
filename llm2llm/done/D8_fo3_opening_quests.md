# D8 - FO3 opening quests: what each stage means

Goal: for the Fallout 3 vault intro quests below, say what each stage number means and which stage normally follows, from public docs (UESP "Fallout 3:Quests", GECK wiki quest walkthroughs, Fallout wiki). We give the real quest IDs and the real stage numbers from the game files, so you only add meaning. No dialogue text, no invented stage numbers.

Deliver ONE file named `fo3_opening_quests.txt`, one line per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | next_stage_or_end | source_url`
Unknown stage: leave meaning empty and write `?: reason` in the source field. Partial is fine, never guess.

Template (2 filled rows):
```
CG01 | 10 | player is a baby in the delivery room | 20 | https://fallout.fandom.com/wiki/Baby_Steps
CG01 | 100 | quest finished, birthday party begins | end | https://fallout.fandom.com/wiki/Baby_Steps
```

Input. Format: `FormID EDID: stage[L][flags]`; L = stage has a journal log entry, [Complete] = stage completes the quest. Stages without L are silent / script-only (often internal steps).
```
0x0001F388 CG00: 0 5 6 8 9 10 18 20 22 38 40 42 60 61 62 65 80 85 90 100
0x00014E83 CG01: 0 5 10L 12 14 16 18 20L 30L 40L 50 60L 70L 72 73 74 75 80L 90 100L[Complete]
0x00014E84 CG02: 0 5 6 7 8 10L 12L 15 16 20 21 22 23 30 32 34 35 36 38 40L 42 44 50L 55 60L 70 80L 90 95 98 100L[Complete]
0x00014E85 CG03: 0 5 6 10 15 20 25 28 30 40 42 45 50 55 60 70 80 90 100L[Complete]
0x00014E86 CG04: 0 2 3 4 5 8 10L 12 15 18 20 21 22 23 24 30 31 33 35 36 38 40 45 50 60L 80L 100L 110L 120L 140L 141 142 144 145 150 200
0x00014E87 MQ01: 0 10 20 40 50 52 55 56 58 60 62 70 71 72 74 75 80 81 82 84 86 88 90 95 100 101 102 104 105 110 112 115 120 140 141 142 143 144 146 150 175[Complete] 200L[Complete] 210[Complete] 250[Complete]
```

Names for orientation (public titles): CG01 = Baby Steps, CG02 = Growing Up Fast, CG03 = Future Imperfect, CG04 = Escape!, MQ01 = Following in His Footsteps. CG00 is the character-generation helper quest (no title).
Cover CG00 to CG04 first, MQ01 last.
