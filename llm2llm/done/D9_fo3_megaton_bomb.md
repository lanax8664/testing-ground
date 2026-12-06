# D9 - FO3 Megaton bomb quest: stage meanings and outcomes

Goal: explain the quest line about the bomb in Megaton (disarm vs detonate, Tenpenny Tower side). We give the real quest IDs, stage numbers and globals from the game files; you add the meaning of each stage and the world consequence, from public docs only (UESP "Fallout 3:The Power of the Atom" and "Fallout 3:Tenpenny Tower", GECK wiki, Fallout wiki). No dialogue text, no invented IDs or stage numbers.

Deliver ONE file named `fo3_megaton.txt`, one line per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | outcome: disarm / detonate / both / neutral | world_effect (short, or empty) | source_url`
Then a second block headed `# globals` with one line per global: `global_edid | what it controls | source_url`.
Unknown: leave empty and write `?: reason` in the source field. Partial is fine, never guess.

Template (2 filled rows):
```
MS11 | 200 | bomb disarmed, quest complete | disarm | Megaton stays intact | https://fallout.fandom.com/wiki/The_Power_of_the_Atom
MS11 | 210 | bomb detonated, quest complete | detonate | Megaton cell replaced by crater version | https://fallout.fandom.com/wiki/The_Power_of_the_Atom
# globals
MegatonDestroyed | set to 1 after the bomb goes off | https://...
```

Input quests (FormID EDID: stages; L = stage has a journal log entry; [Complete]/[Fail] = ends the quest):
```
0x00014E9E MS11: 0 10 15 30 40 50L 60 200L[Complete] 210[Complete] 255[Fail]
0x0003DA2A MS11Fin: 1L
0x00014E9F MS12: 10 20 100 120 200[Complete] 250
0x0001CE93 MS12Fin: 1 2
```
Related quests with no stage table to give (just say what they do, one line each): 0000413C ConvMegaton, 00003B31 DialogueMegaton, 000173D8 FreeformMegaton, 00018F93 DialogueTenpenny, 00098CE8 FreeformTenpenny. Titles for orientation: MS11 = The Power of the Atom, MS12 = Tenpenny Tower.

Input globals (FormID EDID):
```
0001EECD MegatonDestroyed
00073A79 MegatonNormalWeatherChance
00073A78 MegatonDestroyedWeatherChance
```
