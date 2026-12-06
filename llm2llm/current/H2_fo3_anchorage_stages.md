# H2 - Operation Anchorage quest chain stages

Goal: give the meaning of every stage of the Operation Anchorage add-on quests (Anchorage.esm: DLC02OA1 0x010009BE, OA2 0x010009BF, OA3 0x010009C0, OA4 0x010014F6, DLC02OAFin 0x01002233) so the add-on runner can log and test each stage.

Deliver ONE file named `fo3_anchorage_stages.txt`, one row per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | what_sets_it (max 12 words) | source_url`

Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc); one source URL per row; no game text (no dialogue, no log or objective quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; empty file with a reason is allowed. The simulation world is DLC02AnchorageBattle; entry stages are already in dlc_entry.toml (OA1 stage 10).
The stage list below is decoded from the real ESMs by us (`stage[C]` = the stage completes the quest; after `|` is the stage's result script, first 130 chars, game code only). Your job is only the meaning of each stage in the quest's story and what sets it.

Template (2 rows; facts from the data, the URLs are the format):
```
DLC02OA1 | 200 | quest complete, 100 XP, achievement 51 | finishing the last objective (stage 40) | https://fallout.fandom.com/wiki/Aiding_the_Outcasts
DLC02OA1 | 10 | first objective shown, start message | quest start (start-game-enabled) | https://fallout.fandom.com/wiki/Aiding_the_Outcasts
```
Input:
```
# 0x010009BE DLC02OA1
0 | RadioEnclaveRef.Enable; 
10 | SetObjectiveDisplayed DLC02OA1 10 1; ShowMessage DLC02StartMessage; if ( MS16Vault101ExternalRadioREF.GetDisabled == 0 ); set DLC0
15 | SetObjectiveCompleted DLC02OA1 10 1; SetObjectiveDisplayed DLC02OA1 15 1; Set DLC02OA1.MorrillGreet to 1
17 | SetObjectiveCompleted DLC02OA1 15 1; SetObjectiveDisplayed DLC02OA1 17 1
20 | if (GetObjectiveDisplayed DLC02OA1 10 == 1 ); SetObjectiveCompleted DLC02OA1 10 1; endif; if (GetObjectiveDisplayed DLC02OA1 15 ==
30 | SetObjectiveCompleted DLC02OA1 10 1; SetObjectiveCompleted DLC02OA1 15 1; SetObjectiveCompleted DLC02OA1 20 1; SetObjectiveDisplay
40 | if ( GetObjectiveDisplayed DLC02OA1 20 == 1 ); SetObjectiveCompleted DLC02OA1 20 1; endif; if ( GetObjectiveDisplayed DLC02OA1 30 
45 | SetObjectiveCompleted DLC02OA1 40 1; SetObjectiveDisplayed DLC02OA1 45 1
50 | ForceSave; SetObjectiveCompleted DLC02OA1 45 1; SetObjectiveDisplayed DLC02OA1 50 1
200[C] | SetObjectiveCompleted DLC02OA1 40 1; StopQuest DLC02OA1; AddAchievement 51; RewardXP 100
# 0x010009BF DLC02OA2
0 | 
200[C] | StopQuest DLC02OA2; CompleteAllObjectives DLC02OA2; StartQuest DLC02OA3; SetObjectiveDisplayed DLC02OA3 10 1; Set DLC02OA3.OA3Expl
# 0x010009C0 DLC02OA3
0 | 
200[C] | CompleteAllObjectives DLC02OA3; StopQuest DLC02OA3; set DLC02StrikeTeam.STDialogOff to 1; setstage DLC02OA4 10; AddAchievement 53;
# 0x010014F6 DLC02OA4
5 | 
10 | SetObjectiveDisplayed DLC02OA4 10 1
20 | SetObjectiveCompleted DLC02OA4 10 1; SetObjectiveDisplayed DLC02OA4 20 1; 
30 | SetObjectiveCompleted DLC02OA4 20 1; SetObjectiveDisplayed DLC02OA4 30 1; 
40 | SetObjectiveCompleted DLC02OA4 30 1; SetObjectiveDisplayed DLC02OA4 40 1; Set DLC02OA4.Freeze to 1; DLC02GeneralChaseRef.Moveto DL
50 | SetObjectiveCompleted DLC02OA4 40 1; SetObjectiveDisplayed DLC02OA4 50 1; 
60 | SetObjectiveCompleted DLC02OA4 50 1; SetObjectiveDisplayed DLC02OA4 60 1; Player.AddPerk PowerArmorTraining
70 | SetObjectiveCompleted DLC02OA4 60 1; SetObjectiveDisplayed DLC02OA4 70 1
200[C] | StopQuest DLC02OA4; StartQuest DLC02OAFin; CompleteAllObjectives DLC02OA4; AddAchievement 54; RewardXP 100; 
# 0x01002233 DLC02OAFin
```
