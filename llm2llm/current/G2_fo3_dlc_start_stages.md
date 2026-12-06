# G2 - FO3 The Pitt and Broken Steel: start stages and triggers

Goal: say how each add-on starts (quest, stage, trigger the player does) and what its listed stages mean, so the add-on entry table can name real stages (Anchorage is done in dlc_entry.toml).

Deliver ONE file named `fo3_dlc_start.txt`, one line per row, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | what_starts_it (max 12 words) | source_url`
Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc, xEdit docs); one source URL per row; no game text (no dialogue/books/notes quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; no Python. Pitt: radio signal quest DLC01Quest01Radio 0x010021F2, quest DLC01Quest01 0x0100108C (Into The Pitt); Broken Steel: DLC03BS00 0x0100837B (transition), DLC03PostQuest 0x01008C72, DLC03BS1 0x01000802 (Death From Above), MQ11 override and MQA in BrokenSteel.esm. Quests without stages in the data (DLC01Quest01Radio, DLC03BS00, DLC03PostQuest) are script-driven: give the trigger only, stage empty.

Template (2 rows; the first facts are from the game data, the rest is the format):
```
DLC01Quest01 | 200 | quest complete, 150 XP, DLC01Quest02 starts | finishing the last objective | https://fallout.fandom.com/wiki/Into_The_Pitt
DLC03BS1 | 200 | quest complete, 1300 XP, DLC03BS2 starts | finishing stage 50 | https://fallout.fandom.com/wiki/Death_From_Above
```
Input (from Fallout3.esm / DLC esm, decoded by us; stage | functions and targets its script runs):
```
# 0x0100108C DLC01Quest01 (ThePitt.esm)
0 | MoveTo DLC01RadioTowerMARKER
10 | SetObjectiveDisplayed, disable, enable
50 | Disable, SetObjectiveCompleted, SetObjectiveDisplayed
51 | Disable, SetObjectiveCompleted, SetObjectiveDisplayed
90 | MoveTo DLC01WernherSlaverCampMoveToMARKER, SetObjectiveCompleted, SetObjectiveDisplayed, evp
91 | SetObjectiveCompleted
100 | Disable, SetObjectiveCompleted, SetObjectiveDisplayed, ShowMap, enable
150 | Disable, SetObjectiveCompleted, SetObjectiveDisplayed
175 | SetObjectiveCompleted
199 | SetObjectiveCompleted, SetObjectiveDisplayed, SetStage DLC01Quest01 200, SetStage DLC01Quest02 10
200[C] | AddAchievement 55, AddItem, RemoveItem, RewardXP 150, SetStage DLC01Quest02 10, StopQuest DLC01Quest01
# 0x01000802 DLC03BS1 (BrokenSteel.esm)
0 | Disable, Enable
1 | AddScriptPackage, imod, rimod
2 | EVP, EnablePlayerControls, RemoveScriptPackage, SetLastExtDoorActivated
10 | 
20 | SetObjectiveCompleted, SetObjectiveDisplayed, Unlock
30 | SetObjectiveCompleted, SetObjectiveDisplayed
40 | Disable, SetObjectiveCompleted, SetObjectiveDisplayed
50 | Disable, EVP, Moveto CitEntranceHallMARKER, SetObjectiveCompleted, SetObjectiveDisplayed
200[C] | AddAchievement 59, RewardXP 1300, SetStage DLC03BS2 10, StopQuest DLC03BS1
# BrokenSteel.esm MQ11 (0x00014E91) overridden stages
0 | 
1 | Disable, Lock, SetOpenState, enable
2 | StopLook
10 | SetObjectiveCompleted, SetObjectiveDisplayed
20 | SetAV, SetEssential, SetObjectiveCompleted, SetObjectiveDisplayed
25 | EVP
30 | EVP, Enable, MoveTo MQ11AutumnMarker, SetAV, SetEssential, SetGhost, SetObjectiveCompleted, SetObjectiveDisplayed, SetOpenState, SetStage MQ11LD 1, SetStage MQ11LD 10, disable
40 | Disable, Enable, Lock, MoveTo MQ11AutumnMarker, Playgroup, SetEssential, SetObjectiveCompleted, SetObjectiveDisplayed, SetOpenState, SetStage MQA 10
50 | SetObjectiveCompleted, SetObjectiveDisplayed
60 | SetObjectiveCompleted, SetObjectiveDisplayed
61 | SetObjectiveCompleted, SetObjectiveDisplayed
200[C] | RewardXP 1200, SetObjectiveCompleted, SetStage MQA 200, StopQuest MQ11
```
