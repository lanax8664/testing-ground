# E9 - FO3 opening quests: meaning of stages (CG00 CG01 CG02)

Goal: say what each listed quest stage means (what the player does or what the script sets up), so our quest runner can show the right objective. The stage numbers are real (from Fallout3.esm); the second column lists only the script FUNCTION NAMES the stage runs (no text). Use public docs: UESP/Fallout wiki walkthroughs of the Vault 101 opening (CG00 birth, CG01 Baby Steps, CG02 Growing Up Fast, CG03 Future Imperfect, CG04 Escape!, MQ01 Following in His Footsteps).

Deliver ONE file named `fo3_opening_a.txt`, one line per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | next_stage_or_end | source_url`
Rules: no game text is given or wanted; no invented IDs, stage numbers or numbers (leave empty and write `?: reason` in the source field; partial is fine). Sources: UESP, GECK wiki, Fallout wiki only; every row names its source URL.

Template (2 filled rows):
```
CG04 | 5 | talk to Amata about escaping the Vault | 8 | https://fallout.fandom.com/wiki/Escape%21
CG02 | 10 | enjoy the birthday party and speak with guests | 12 | https://fallout.fandom.com/wiki/Growing_Up_Fast
```

Input (stage | function names its script calls; empty = the stage has no script):
```
# 0x0001F388 CG00 (birth, no title)
0 | SetLocationSpecificLoadScreensOnly, SetInCharGen, setstage CG00 5
5 | disableplayercontrols, addscriptpackage
6 | playSound
8 | addscriptpackage, TriggerScreenBlood, playSound
9 | SetNoActivationSound
10 | addScriptPackage
18 |
20 | addScriptPackage
22 |
38 |
40 | GetPlayerName, addScriptPackage
42 |
60 | ShowRaceMenu
61 |
62 | addScriptPackage
65 | MatchRace, MatchFaceGeometry
80 | addScriptPackage, enable
85 |
90 | playSound
100 | removescriptpackage, disable, stopQuest CG00 , SetPCYoung, setstage CG01 0
```
```
# 0x00014E83 CG01 Baby Steps
0 | setstage CG01 5, setscale
5 | SetLocationSpecificLoadScreensOnly, SetInCharGen, enable, EnablePlayerControls, DisablePlayerControls, AutoDisplayObjectives, SetNoActivationSound, SetPCToddler, SetPCYoung, playBink
12 | setObjectiveCompleted, DisablePlayerControls
14 |
16 | setOpenState
18 | setOpenState, Lock, setstage CG01 20
50 | setObjectiveCompleted
60 | setStage CGTutorial 20
70 |
72 | Unlock, setOpenState, Lock
73 |
74 |
75 | Unlock
90 | completeAllObjectives, AutoDisplayObjectives, KillQuestUpdates, playSound
```
```
# 0x00014E84 CG02 Growing Up Fast
0 | setstage CG02 5
5 | SetLocationSpecificLoadScreensOnly, SetInCharGen, DisablePlayerControls, SetPCYoung, AgeRace, removeallitems, additem, equipitem, enable, playBink, look, IgnoreCrime
6 | setOpenState, look
7 |
8 |
12 | EnablePlayerControls, autosave, setObjectiveDisplayed, enable, setstage CGTutorial 50, ForceRadioStationUpdate
15 | SayTo
16 | Say
21 | additem, setstage CG02 34
22 | addNote
23 | additem, setstage CG02 34
32 |
34 |
35 | setTalkingActivatorActor
36 |
38 | setTalkingActivatorActor
42 | removeitem, SetOpenState, Lock
44 | additem, equipitem, unlock, EnablePlayerControls, setObjectiveCompleted
55 | setObjectiveCompleted, enable
60 | setObjectiveDisplayed, setstage CGTutorial 70
70 | setObjectiveCompleted, SetQuestObject
80 | setObjectiveDisplayed, SayTo
90 | setObjectiveCompleted, DisablePlayerControls, SayTo
95 | CompleteAllObjectives, unequipitem
98 | playSound
```
