# H6 - Side quest stage meanings: Those!, Wasteland Survival Guide, Agatha's Song, Oasis

Goal: give the meaning of every stage of the four side quests MS04 (0x00014E97), MS03 (0x00014E96), MS17 (0x00014EA4), MS10 (0x0002A274) in Fallout3.esm (not covered by G7/F10).

Deliver ONE file named `fo3_side_stages.txt`, one row per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | what_sets_it (max 12 words) | source_url`

Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc); one source URL per row; no game text (no dialogue, no log or objective quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; empty file with a reason is allowed. 
The stage list below is decoded from the real ESMs by us (`stage[C]` = the stage completes the quest; after `|` is the stage's result script, first 130 chars, game code only). Your job is only the meaning of each stage in the quest's story and what sets it.

Template (2 rows; facts from the data, the URLs are the format):
```
MS04 | (helper fills) | (helper fills) | (helper fills) | (helper fills)
MS10 | (helper fills) | (helper fills) | (helper fills) | (helper fills)
```
Input:
```
# 0x00014E97 MS04
10 | SetObjectiveDisplayed MS04 10 1; ShowMap GrayditchMapMarkerRef; 
20 | if ( GetObjectiveDisplayed MS04 10 == 1 ); SetObjectiveDisplayed MS04 20 1; SetObjectiveCompleted MS04 10 1; endif
30 | if ( GetObjectiveDisplayed MS04 35 == 0 ); SetObjectiveDisplayed MS04 30 1; endif; if ( GetObjectiveDisplayed MS04 20 == 1 ); SetO
40 | SetObjectiveDisplayed MS04 40 1; SetObjectiveDisplayed MS04 42 1; MS04HatcheryDoor.Unlock
45 | SetObjectiveCompleted MS04 40 1; SetObjectiveDisplayed MS04 45 1; Set MS04.ChamberSecure to 1
50 | if ( GetObjectiveDisplayed MS04 45 == 1 ); SetObjectiveCompleted MS04 45 1; endif; if ( GetStageDone MS04 10 == 1 ); SetObjectiveD
60 | if ( GetObjectiveDisplayed MS04 50 == 1 ); SetObjectiveCompleted MS04 50 1; endif; SetObjectiveDisplayed MS04 60 1; BryanWilksRef.
100[C] | RewardXP 300; if (GetDeadCount DoctorLesko == 0 ); DocLeskoRef.Moveto MS04FinLeskoMarker; LeskoRobotRef.Moveto MS04FinLeskoRobotMa
# 0x00014E96 MS03
0 | 
2 | SetObjectiveDisplayed MS03 2 1
5 | ;SetObjectiveCompleted MS03 2 1; ;SetObjectiveDisplayed MS03 5 1; Set MS03.MS03a to 1
10 | ;Set Moira to enter this new data; ;set MS03.MoiraDataEntry to 1; ;MoiraBrownREF.evp; ; ;Add player reward; player.addItem MS03a1F
14 | ;Add player reward; player.addItem MS03a1FoodReward 1; player.addItem MS03Sanitizer 1; player.addnote MS03SanitizerNote; ; ;Set Mo
20 | set MoiraBrownREF.BeginMedicalServices to 1
21 | ;Add player reward; player.addItem MS03a2RadAwayReward 1; player.addItem MS03a2RadXReward 1; ; ;Set Moira to enter this new data; 
24 | set MoiraBrownREF.BeginMedicalServices to 1
25 | ;Add player reward; player.addItem MS03a2RadAwayReward 1; player.addItem MS03a2RadXReward 1; ; ;Perform radiation removal effect a
30 | ;Finish "return" objective; SetObjectiveCompleted MS03 36 1; ; ;Remove bonus objective; SetObjectiveDisplayed MS03 34 0; ; ;Set ne
34 | ;Finish "return" objective; SetObjectiveCompleted MS03 34 1; SetObjectiveCompleted MS03 36 1; ; ;Set bonus objective comple, if th
38 | ;SetObjectiveCompleted MS03 5 1; ;SetObjectiveDisplayed MS03 38 1
40 | ;Finish "return" objective and clear others; SetObjectiveDisplayed MS03 44 0; SetObjectiveCompleted MS03 46 1; ; ;Set new tracking
44 | ;Finish "return" objective; SetObjectiveCompleted MS03 46 1; ; ;Set new tracking variables; Set MS03.MS03b1 to 4; ; ;Set bonus obj
50 | ;Finish "return" objective and remove bonus objective; SetObjectiveDisplayed MS03 54 0; SetObjectiveCompleted MS03 56 1; ; ;Set ne
54 | ;Finish "return" objective; SetObjectiveCompleted MS03 56 1; SetObjectiveCompleted MS03 54 1; ; ;Set new tracking variables; Set M
60 | set MoiraBrownREF.BeginMedicalServices to 1
61 | ;Finish "return" objective; SetObjectiveCompleted MS03 66 1; SetObjectiveDisplayed MS03 64 0; ; ;Set new tracking variables; Set M
64 | set MoiraBrownREF.BeginMedicalServices to 1
65 | ;Finish "return" objective; SetObjectiveCompleted MS03 66 1; SetObjectiveCompleted MS03 64 1; ; ;Set new tracking variables; Set M
68 | ;SetObjectiveCompleted MS03 38 1; ;SetObjectiveDisplayed MS03 68 1
70 | ;Finish "return" objective and remove bonus objective; SetObjectiveDisplayed MS03 74 0; SetObjectiveDisplayed MS03 76 0; SetObject
74 | ;Finish "return" objective; SetObjectiveCompleted MS03 74 1; SetObjectiveCompleted MS03 76 1; SetObjectiveCompleted MS03 78 1; ; ;
80 | ;Finish "return" objective and remove bonus; SetObjectiveDisplayed MS03 84 0; SetObjectiveCompleted MS03 88 1; ; ;Set new tracking
84 | ;Finish "return" objective; SetObjectiveCompleted MS03 88 1; ; ;Set new tracking variables; Set MS03.MS03c2 to 4; ; ;Add player re
90 | ;Finish "return" objective; SetObjectiveDisplayed MS03 94 0; SetObjectiveCompleted MS03 98 1; ; ;End QuestObject essentialness; Se
94 | ;Finish "return" objective; SetObjectiveCompleted MS03 98 1; ; ;End QuestObject essentialness; SetQuestObject MS03LibraryArchivesH
100 | SetObjectiveCompleted MS03 68 1; SetObjectiveDisplayed MS03 100 1
105 | SetObjectiveCompleted MS03 100 1; SetObjectiveDisplayed MS03 105 1
200[C] | addachievement 14; if (player.getitemcount MS03LibraryCatalogueHolotape == 1); player.removeitem MS03LibraryCatalogueHolotape 1; e
210 | ;Give Negative Karma; ;KARMA HIT HANDLED ON MURDER OF GOOD PERSON; ; ;Set Quest Items As Non-Essential; player.removeitem MS03Hist
215[C] | ;Give Negative Karma; rewardkarma -50; ; ;Give Final XP Reward:; if (MS03.ms03a == 4 && MS03.ms03b == 4); RewardXP 100; elseif (MS
225[C] | SetObjectiveCompleted MS03 68 1; ;SetObjectiveDisplayed MS03 225 1; ;SetObjectiveCompleted MS03 225 1; StopQuest MS03; Set RadioGa
250[C] | SetObjectiveCompleted MS03 68 1; ;SetObjectiveDisplayed MS03 250 1; ;SetObjectiveCompleted MS03 250 1; StopQuest MS03; ; ;Remove e
# 0x00014EA4 MS17
10 | SetObjectiveDisplayed MS17 10 1; set MS17.QuestInProgress to 1; if ( MS17.FoundVT == 0 ); ShowMap VaultTecHQMapMarker; SetObjectiv
20 | SetObjectiveCompleted MS17 20 1
30 | SetObjectiveCompleted MS17 30 1
40 | 
50 | SetObjectiveDisplayed MS17 50 1; SetObjectiveCompleted MS17 10 1; SetObjectiveCompleted MS17 20 1; SetObjectiveCompleted MS17 30 1
100[C] | RewardXP 300; Player.RewardKarma 100; set MS17.GaveViolin to 1; Set RadioGalaxyNewsQuest.MS17Clear to ( GameDaysPassed + 1 ); Set 
150[C] | RewardXP 300; Set RadioGalaxyNewsQuest.MS17Clear to ( GameDaysPassed + 1 ); Set RadioGalaxyNewsQuest.ExploitReady to 1; CompleteAl
# 0x0002A274 MS10
5 | ;Resume normal Oasis schedules; MS10CypressRef.Evp; MS10LindenRef.Evp; MS10YewRef.Evp; MS10PoplarRef.Evp
10 | SetObjectiveDisplayed MS10 10 1; set HaroldRef.Named to 1; OasisDoorFromHaroldToOasis.Unlock; MS10BirchRef.Moveto MS10BirchArgueMa
20 | SetObjectiveDisplayed MS10 20 1; SetObjectiveDisplayed MS10 30 1; Player.AddItem MS10TestTubeFull 1; SetQuestDelay MS10 0
30 | ;Sap was used; SetObjectiveCompleted MS10 20 1; SetObjectiveDisplayed MS10 10 0; SetObjectiveDisplayed MS10 30 0; SetObjectiveDisp
35 | ;Liniment was used; SetObjectiveCompleted MS10 30 1; SetObjectiveDisplayed MS10 10 0; SetObjectiveDisplayed MS10 20 0; SetObjectiv
40 | ;Harold Heart killed; SetObjectiveCompleted MS10 10 1; SetObjectiveDisplayed MS10 20 0; SetObjectiveDisplayed MS10 30 0; SetObject
100[C] | CompleteAllObjectives MS10; SetQuestObject MS10Liniment 0; SetQuestObject MS10TestTubeFull 0; Set MS10.MS10Done to 1; StopQuest MS
150 | ;Player Started Combat; Showmessage MS10QuestFailMessage; Set MS10.MS10Done to 1; SetObjectiveDisplayed MS10 10 0; SetObjectiveDis
```
