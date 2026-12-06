# D10 - FO3 Galaxy News Radio / Three Dog: quest and global meanings

Goal: explain which quest stages and globals change what Galaxy News Radio (Three Dog) says or broadcasts. We give the real quest IDs, stage numbers and globals from the game files; you add the meaning from public docs only (UESP "Fallout 3:Galaxy News Radio", "Fallout 3:Wasteland Survival Guide", GECK wiki, Fallout wiki). Do NOT list radio tracks. No dialogue text, no invented IDs or stage numbers.

Deliver ONE file named `fo3_gnr_flags.txt`, one line per stage or global, fields separated by `|`:
`kind(stage|global|quest) | edid | stage_or_empty | meaning (max 12 words) | effect_on_broadcast (short, or empty) | source_url`
Unknown: leave empty and write `?: reason` in the source field. Partial is fine, never guess.

Template (2 filled rows):
```
stage | MQ02 | 200 | quest complete, station is back on the air | Three Dog broadcasts normally | https://fallout.fandom.com/wiki/Galaxy_News_Radio_(quest)
global | GNRDishDone | | set when the dish repair is finished | enables strong signal | https://...
```

Input quests (FormID EDID: stages; L = has journal log entry; [Complete]/[Fail] = ends quest). MQ02 = Galaxy News Radio, MS03 = Wasteland Survival Guide:
```
0x00014E88 MQ02: 0 10L 20L 30L 40L 50L 200L[Complete] 250[Fail]
0x00014E96 MS03: 0 2L 5L 10L 14L 20L 21L 24L 25L 30L 34L 38L 40L 44L 50L 54L 60L 61L 64L 65L 68L 70L 74L 80L 84L 90L 94L 100L 105L 200[Complete] 210L[Fail] 215L[Complete] 225L[Complete] 250L[Complete]
```
Quests without stage table (say in one line what each does): 00025960 DialogueGNR, 00022486 RadioGalaxyNewsQuest, 00059C5D MQ04RadioQuest, 00031ECC MS03Fin, 0006F6BB FFRadioSignals01, 0001FE4E FFRadioSignals03, 0002395B FFRadioSignals04, 0002A3F8 FFRadioSignals05 (FFRadioSignals06..09 and 02 are similar signal-broadcast quests).

Input globals (FormID EDID):
```
00058FB0 MQ01ThreeDogTellInfo
0009935F GNRDishDone
```
