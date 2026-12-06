# H3 - The Pitt quest chain stages

Goal: give the meaning of every stage of the The Pitt quests (ThePitt.esm: DLC01Quest01 0x0100108C, Quest02 0x0100108B, Quest03 0x0100108D, Quest03fin 0x01007353) so the add-on runner can log and test each stage.

Deliver ONE file named `fo3_pitt_stages.txt`, one row per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | what_sets_it (max 12 words) | source_url`

Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc); one source URL per row; no game text (no dialogue, no log or objective quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; empty file with a reason is allowed. Quest01 stages are also in G2; give them anyway if you know them.
The stage list below is decoded from the real ESMs by us (`stage[C]` = the stage completes the quest; after `|` is the stage's result script, first 130 chars, game code only). Your job is only the meaning of each stage in the quest's story and what sets it.

Template (2 rows; facts from the data, the URLs are the format):
```
DLC01Quest01 | 200 | quest complete, 150 XP, achievement 55, Quest02 starts | last objective done | https://fallout.fandom.com/wiki/Into_The_Pitt
DLC01Quest01 | 100 | (helper fills) | (helper fills) | (helper fills)
```
Input:
```
# 0x0100108C DLC01Quest01
0 | ;Quest Setup for testing; ; player.MoveTo DLC01RadioTowerMARKER
10 | ;Initial stage, set when DLC Loads; ; SetObjectiveDisplayed DLC01Quest01 10 1; DLC01FF003EnableMarker.disable; DLC01RadioStationRE
50 | ;Player must find Slave Outfit; ; SetObjectiveCompleted DLC01Quest01 10 1; SetObjectiveDisplayed DLC01Quest01 50 1; DLC01RadioStat
51 | SetObjectiveCompleted DLC01Quest01 10 1; SetObjectiveDisplayed DLC01Quest01 51 1; DLC01RadioStationREF.Disable
90 | ;Player has Slave Outfit, must return to Wernher; ; SetObjectiveCompleted DLC01Quest01 50 1; SetObjectiveDisplayed DLC01Quest01 90
91 | SetObjectiveCompleted DLC01Quest01 51 1
100 | SetObjectiveCompleted DLC01Quest01 10 1; SetObjectiveDisplayed DLC01Quest01 100 1; ; DLC01RadioTowerMapMarker.Disable; DLC01RadioT
150 | ;Player has reached the end of Wernher's escort.; ; SetObjectiveCompleted DLC01Quest01 100 1; SetObjectiveDisplayed DLC01Quest01 1
175 | ;Player has had belongings taken.; ; SetObjectiveCompleted DLC01Quest01 175 1
199 | SetObjectiveCompleted DLC01Quest01 200 1; SetObjectiveDisplayed DLC01Quest01 210 1; ; SetStage DLC01Quest01 200; SetStage DLC01Que
200[C] | ;Quest Complete; ; Set DLC01DowntownAmbushControlREF.AmbushCheck to 1; DLC01WernherREF.RemoveItem DLC01WernherWeap44MagnumScoped 9
# 0x0100108B DLC01Quest02
0 | ;Test start scripting; ; SetStage DLC01Quest01 10; SetStage DLC01Quest01 50; SetStage DLC01Quest01 100; SetStage DLC01Quest01 150;
10 | ;Player must find Midea; ; SetObjectiveDisplayed DLC01Quest02 10 1; DLC01JacksonREF.disable; StopQuest DLC01Quest01
15 | ;Player must meet with Midea in private; ; SetObjectiveCompleted DLC01Quest02 10 1; SetObjectiveDisplayed DLC01Quest02 15 1
50 | ;Player is sent to the Steel Mill; ; SetObjectiveCompleted DLC01Quest02 15 1; SetObjectiveDisplayed DLC01Quest02 49 1; SetObjectiv
75 | ;Return to Midea; ; SetObjectiveCompleted DLC01Quest02 50 1; SetObjectiveDisplayed DLC01Quest02 75 1; ; Player.AddPerk DLC01AutoAx
100 | ;Listen to Ashur's speech; ; DLC01AshurREF.MoveTo DLC01AshurGiveSpeechMarker; DLC01AshurSpeechEnableMarker.Disable; DLC01SlaveStoc
120 | ;Player must sign up for the Arena; ; SetObjectiveCompleted DLC01Quest02 100 1; SetObjectiveDisplayed DLC01Quest02 120 1; DLC01Hol
125 | ; Enter the Arena; ; SetObjectiveCompleted DLC01Quest02 120 1; SetObjectiveDisplayed DLC01Quest02 124 1; SetObjectiveDisplayed DLC
130 | ;Enter the Arena, defeat the first opponent; ; SetObjectiveCompleted DLC01Quest02 125 1; SetObjectiveDisplayed DLC01Quest02 124 0;
135 | ;Opponent defeated, leave the arena; ; DLC01PhaedraREF.evp; DLC01PhaedraREF.MoveTo DLC01FaydraGreetPlayerAfterFightMARKER; SetObje
140 | ;Player left Arena after the first win, get ready for next fight; ; SetObjectiveCompleted DLC01Quest02 135 1; SetObjectiveDisplaye
145 | ;Enter the arena again, fight opponent; ; SetObjectiveCompleted DLC01Quest02 140 1; SetObjectiveDisplayed DLC01Quest02 139 0; SetO
150 | ;Second opponent defeated, player must leave arena; ; DLC01PhaedraREF.evp; DLC01PhaedraREF.MoveTo DLC01FaydraGreetPlayerAfterFight
155 | ;Second fight won, player has left the arena; ; SetObjectiveCompleted DLC01Quest02 150 1; SetObjectiveDisplayed DLC01Quest02 150 1
160 | ;Player left Arena after the second win, get ready for next fight; ; SetObjectiveCompleted DLC01Quest02 150 1; SetObjectiveDisplay
165 | ;Enter the arena again, fight third opponent; ; SetObjectiveCompleted DLC01Quest02 160 1; SetObjectiveDisplayed DLC01Quest02 159 0
170 | ;Second opponent defeated, player leaves arena; ; SetObjectiveCompleted DLC01Quest02 165 1; SetObjectiveDisplayed DLC01Quest02 170
200[C] | ;Quest complete; ; CompleteAllObjectives DLC01Quest02; ; SteelMill03to01REF.Unlock; DLC01MillToHavenGateREF.Unlock; MarketSquareto
# 0x0100108D DLC01Quest03
0 | DLC01AshurREF.moveto DLC01TP03AshurPlayerWait; DLC01AshurREF.evp; SetEssential DLC01Ashur 0; SetEssential DLC01Midea 0; ; ;Set Kre
10 | setObjectiveCompleted DLC01Quest03 5 1; setObjectiveDisplayed DLC01Quest03 10 1; SetEssential DLC01Krenshaw 0
20 | setObjectiveCompleted DLC01Quest03 10 1; setEnemy DLC01CombatSlaves DLC01CombatRaiders ; setEnemy DLC01PittSlaveFaction DLC01PittR
22 | setObjectiveDisplayed DLC01Quest03 20 1
30 | setObjectiveCompleted DLC01Quest03 20 1; if DLC01Quest03.PathA == -1; setObjectiveDisplayed DLC01Quest03 37 1; elseif DLC01Quest03
50 | setObjectiveDisplayed dlc01Quest03 30 0; setObjectiveDisplayed dlc01Quest03 32 1; setObjectiveCompleted dlc01Quest03 32 1; ; ;Set 
55 | setObjectiveDisplayed dlc01Quest03 30 0; setObjectiveDisplayed dlc01Quest03 37 1; setObjectiveCompleted dlc01Quest03 37 1; setObje
70 | if player.getitemcount DLC01Baby == 0; setObjectiveCompleted DLC01Quest03 70 1; setObjectiveCompleted DLC01Quest03 71 1; setObject
95 | if DLC01Quest03.PathA == -1; setObjectiveDisplayed DLC01Quest03 97 1; elseif DLC01Quest03.PathB == -1; setObjectiveDisplayed DLC01
100 | if player.getItemCount DLC01Baby > 0; setObjectiveDisplayed DLC01Quest03 90 0; setObjectiveDisplayed DLC01Quest03 92 1; setObjecti
105 | player.removeitem DLC01Baby 1 1; showMessage DLC01BabyDrop; DLC01WernerCribREF.playGroup Backward 1; ;player.additem DLC01Scramble
150 | DLC01AshurREF.enable; DLC01AshurREF.moveto DLC01TP03AshurPlayerWait; setObjectiveCompleted DLC01Quest03 100 1; setObjectiveDisplay
155 | ;Lights go out!; setObjectiveCompleted DLC01Quest03 105 1; setObjectiveDisplayed DLC01Quest03 195 1; ; ;Ashur & Sandra's confronta
156 | 
157 | 
158 | 
159 | 
200[C] | ;Now you get rewards.; ;Player.addperk DLC01BoosterShot - ADDED DURING DIALOGUE; Player.addnote DLC01MillAmmoNote; RewardXP 150; p
205[C] | ;Now you get rewards; Player.addperk DLC01BoosterShot; ShowMessage DLC01PerkBoosterShotMessageBox; Player.addnote DLC01MillAmmoNot
255 | showMessage DLC01QuestFailedBabyMessage; if player.getitemcount DLC01Baby > 0; DLC01MideaHutMarker.placeatme DLC01Beth; endif; sto
# 0x01007353 DLC01Quest03fin
```
