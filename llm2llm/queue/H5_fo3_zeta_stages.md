# H5 - Mothership Zeta main quest chain stages

Goal: give the meaning of every stage of the three Mothership Zeta main quests (Zeta.esm: DLC05MZ1 0x01000802, MZ2 0x01000803, MZ3 0x01000804) so the add-on runner can log and test each stage.

Deliver ONE file named `fo3_zeta_stages.txt`, one row per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | what_sets_it (max 12 words) | source_url`

Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc); one source URL per row; no game text (no dialogue, no log or objective quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; empty file with a reason is allowed. Stages 0/2 of MZ2 look like test starts; say so if the docs show it.
The stage list below is decoded from the real ESMs by us (`stage[C]` = the stage completes the quest; after `|` is the stage's result script, first 130 chars, game code only). Your job is only the meaning of each stage in the quest's story and what sets it.

Template (2 rows; facts from the data, the URLs are the format):
```
DLC05MZ1 | 200 | quest complete, 300 XP, achievement 69, MZ2 starts | finishing the last objective | https://fallout.fandom.com/wiki/Not_of_This_World
DLC05MZ3 | 200 | quest complete, 600 XP, achievement 71 | last objective done | https://fallout.fandom.com/wiki/This_Galaxy_Ain%27t_Big_Enough...
```
Input:
```
# 0x01000802 DLC05MZ1
10 | SetObjectiveDisplayed DLC05MZ1 10 1; DLC05AlienRadioBeaconRef.Enable
20 | SetObjectiveCompleted DLC05MZ1 10 1; SetObjectiveDisplayed DLC05MZ1 20 1
30 | SetObjectiveCompleted DLC05MZ1 10 1; SetObjectiveCompleted DLC05MZ1 20 1; SetObjectiveCompleted DLC05MZ1 25 1; SetObjectiveComplet
35 | ;SetObjectiveCompleted DLC05MZ1 30 1; SetObjectiveDisplayed DLC05MZ1 35 1; if ( DLC05MZ1.DLC05MZ1Fight == -1 ); SetObjectiveComple
40 | ;SetObjectiveCompleted DLC05MZ1 35 1; SetObjectiveDisplayed DLC05MZ1 40 1
50 | SetObjectiveCompleted DLC05MZ1 35 1; SetObjectiveCompleted DLC05MZ1 40 1; SetObjectiveDisplayed DLC05MZ1 50 1; SetObjectiveDisplay
60 | 
70 | 
200[C] | SetObjectiveCompleted DLC05MZ1 50 1; StartQuest DLC05MZ2; RewardXP 300; addachievement 69; if DLC05MZ2.MZ2Unfrozen < 1; SetObjecti
# 0x01000803 DLC05MZ2
0 | ;Test Start for DLC05MZ2; StopQuest DLC05MZ1; StartQuest DLC05MZ2; DLC05SallyRef.Moveto Player; DLC05SomahRef.Moveto Player; SetOb
2 | set DLC05MZ2.MZ2SomahFollow to 0; set DLC05MZ2.MZ2TercorienFollow to 0; set DLC05MZ2.MZ2PaulsonFollow to 0; set DLC05MZ2.MZ2Follow
200[C] | ;Quest Complete; addachievement 70; RewardXP 300; StopQuest DLC05MZ2; StopQuest DLC05HQ; StopQuest DLC05Asm; CompleteAllObjectives
# 0x01000804 DLC05MZ3
5 | SetObjectiveDisplayed DLC05MZ3 5 1; StopQuest DLC05FF01; set DLC05hubToSewer01.state to -1
10 | DLC05SomahRef.EVP; SetObjectiveCompleted DLC05MZ3 5 1; SetObjectiveDisplayed DLC05MZ3 10 1; set DLC05ExLabToEngineCoreDoor.state t
20 | SetObjectiveDisplayed DLC05MZ3 20 1
25 | SetObjectiveCompleted DLC05MZ3 10 1; SetObjectiveCompleted DLC05MZ3 20 1; SetObjectiveDisplayed DLC05MZ3 25 1; DLC05FixButton.acti
30 | SetObjectiveCompleted DLC05MZ3 25 1; SetObjectiveDisplayed DLC05MZ3 30 1
40 | SetObjectiveCompleted DLC05MZ3 30 1; SetObjectiveDisplayed DLC05MZ3 40 1
50 | SetObjectiveDisplayed DLC05MZ3 50 1
60 | SetObjectiveDisplayed DLC05MZ3 60 1
200[C] | SetObjectiveCompleted DLC05MZ3 40 1; addachievement 71; RewardXP 600; DLC05EndDoorSwap.Enable; set DLC05EngineCoreDoorREF.State to
```
