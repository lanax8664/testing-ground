# E10 - FO3 opening quests: meaning of stages (CG03 CG04 MQ01)

Goal: say what each listed quest stage means (what the player does or what the script sets up), so our quest runner can show the right objective. The stage numbers are real (from Fallout3.esm); the second column lists only the script FUNCTION NAMES the stage runs (no text). Use public docs: UESP/Fallout wiki walkthroughs of the Vault 101 opening (CG00 birth, CG01 Baby Steps, CG02 Growing Up Fast, CG03 Future Imperfect, CG04 Escape!, MQ01 Following in His Footsteps).

Deliver ONE file named `fo3_opening_b.txt`, one line per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | next_stage_or_end | source_url`
Rules: no game text is given or wanted; no invented IDs, stage numbers or numbers (leave empty and write `?: reason` in the source field; partial is fine). Sources: UESP, GECK wiki, Fallout wiki only; every row names its source URL.

Template (2 filled rows):
```
CG04 | 5 | talk to Amata about escaping the Vault | 8 | https://fallout.fandom.com/wiki/Escape%21
CG02 | 10 | enjoy the birthday party and speak with guests | 12 | https://fallout.fandom.com/wiki/Growing_Up_Fast
```

Input (stage | function names its script calls; empty = the stage has no script):
```
# 0x00014E85 CG03 Future Imperfect
0 | setstage CG03 5
5 | SetLocationSpecificLoadScreensOnly, SetInCharGen, enable, disable, DisablePlayerControls, ResetHealth, SetPCYoung, removeallitems, additem, equipitem, playBink, addToFaction, IgnoreCrime
6 |
15 |
20 |
25 |
28 |
30 | addToFaction, IgnoreCrime, RewardKarma
42 | SetObjectiveDisplayed
45 | SetObjectiveDisplayed
50 | DisablePlayerControls
55 |
60 | enable, DisablePlayerControls, SetObjectiveCompleted
90 | completeAllObjectives, enable, playSound
```
```
# 0x00014E86 CG04 Escape!
0 | SetLocationSpecificLoadScreensOnly, SetInCharGen, startQuest CG04 , enable, disable, SetBroadcastState, Lock, lock, DisablePlayerControls, ResetHealth, SetPCYoung, playBink
2 | additem, addscriptpackage, equipitem
3 | RemoveScriptPackage
4 | EnablePlayerControls
8 | removeitem, additem
12 | enable, setstage CGTutorial 90
15 | addToFaction
18 | enable, setrestrained, addToFaction, SetAlly
20 |
21 |
22 |
23 |
24 |
30 | RewardKarma, setRestrained, SetEnemy
31 |
33 | setstage CGTutorial 100
35 | setOpenState, setObjectiveCompleted, setObjectiveDisplayed
36 | equipItem, setalert, look, sayTo
38 | setalert, stoplook, getDetected, say
45 | GetItemCount, removeitem, additemHealthPercent, additem
80 | setObjectiveCompleted, setObjectiveDisplayed
100 | setObjectiveCompleted, setObjectiveDisplayed
110 | getDead, addscriptpackage
120 | setObjectiveCompleted, setObjectiveDisplayed, setalert
140 | setObjectiveCompleted, setObjectiveDisplayed, enable
141 | say
142 | setopenstate
144 |
145 | Unlock
150 | SetLocationSpecificLoadScreensOnly
200 | completeAllObjectives, rewardXP, startQuest MS16 , SetLocationSpecificLoadScreensOnly, SetInCharGen, addachievement, stopQuest CG04 , setstage MQ01 10, disable
```
```
# 0x00014E87 MQ01 Following in His Footsteps
0 |
50 | setstage MQ01LD 50
52 |
55 | setQuestDelay
56 |
58 |
62 |
71 | GetDead, setstage MQ01 72
72 |
74 |
75 | setstage MQ01LD 70
80 | resetHealth
81 |
82 |
84 |
86 |
88 |
90 | setstage MQ01LD 92, setstage MQ01LD 95
95 |
100 | SetObjectiveCompleted, SetObjectiveDisplayed
101 |
102 |
104 | PlaySound3D
105 | setEssential, setstage MQ01LD 105
110 |
112 |
115 |
120 | SetObjectiveDisplayed
140 |
141 | SetObjectiveCompleted, SetObjectiveDisplayed
142 | SetEnemy
143 |
144 | setstage MQ01 150
146 |
150 | setQuestDelay, setEssential
```
