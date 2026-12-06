# F9 - FO3 Broken Steel: main-quest chain DLC03BS1-BS3, level cap 30 and what they change

Goal: say what each listed Broken Steel quest stage means (the objective, or the state the script sets), and what Broken Steel changes after the main quest ends. Stage numbers are real (from BrokenSteel.esm); the right column lists only the script FUNCTION NAMES and quest/stage targets the stage runs (no text). Public docs only: UESP "Fallout 3:Broken Steel", "Fallout 3:Death From Above", "Fallout 3:Shock Value", "Fallout 3:Who Dares Wins"; GECK wiki; Fallout wiki.

Deliver ONE file named `fo3_broken_steel.txt` with two blocks.
Block 1, one line per stage: `quest_edid | stage | meaning (max 12 words) | next_stage_or_end | source_url`
Block 2 (header `# changes`), one line per change: `topic | what Broken Steel changes (max 20 words) | source_url`, covering: level cap 30 and the GMST that sets it, the MQ11 "Take it Back!" / MQ05 ending changes that let the player continue after the main quest, new perks (list below), new karma titles (levels 21-30), the Citadel/Enclave base cells, the water-quest follow-ups (DLC03WQ01..03).
Rules: no invented IDs/stage numbers/numbers; unknown: empty meaning and `?: reason` in the source field; partial is fine. L = journal log entry; [Complete] ends the quest.

Template (2 filled rows):
```
DLC03BS1 | 200 | quest complete, 1300 XP, next quest DLC03BS2 starts | end | https://fallout.fandom.com/wiki/Death_From_Above
# changes
level cap | maximum level rises from 20 to 30 | https://fallout.fandom.com/wiki/Broken_Steel
```
(Stage 200 of DLC03BS1 runs StopQuest DLC03BS1, RewardXP 1300, AddAchievement, SetStage DLC03BS2 10.)

Real IDs. GMST 0x0100107B iMaxCharacterLevel; GMSTs 0x0100B02E..0x0100B04B sKarmicTitle{Evil,Good,Neutral}21..30.
Quests: 0x0100837B DLC03BS00 (transition dialogue, no stage script); 0x01000802 DLC03BS1 Death From Above; 0x01000AFD DLC03BS2 Shock Value; 0x010011AD DLC03BS3 Who Dares Wins;
0x01008C72 DLC03PostQuest (post-quest handling); 0x01003B42 DLC03WQ01 Protecting the Water Way; 0x01003B67 DLC03WQ02 The Amazing Aqua Cura!; 0x01004C75 DLC03WQ03 Holy Water; 0x00014E91 MQ11 Take it Back! (overridden by the DLC).
New perks (PERK FormID EDID): 0x010011BE DLC03Warmonger; 0x010011BF DLC03PartyBoy; 0x010011C0 DLC03PartyGirl; 0x010011C1 DLC03RadTolerance; 0x010011C2 DLC03NervesOfSteel;
0x01003211 DLC03Puppies; 0x01003213 DLC03DeepSleep; 0x01004C6B DLC03AlmostPerfect; 0x01004C6C DLC03NuclearAnomaly; 0x01004C6D DLC03DevilsHighway; 0x01004C6E DLC03KarmicRebalance; 0x01004C6F DLC03EscalatorToHeaven; 0x01004C71 DLC03QuantumChemist.

Input stages (stage | functions/targets of its script; empty = no script):
```
# DLC03BS1
0L | RemapWaterType, disable, Disable, GetDead, Enable, removeitem, SetStage DLC03ConvCitadel 0, SetStage DLC03DialogueCitadel 0, enable, ClearNoActivationSound, setstage DLC03Encounters 10, SetStage DLC03WQFunctions 0
1 | AddScriptPackage, GetStageDone
2 | RemoveScriptPackage, SetLastExtDoorActivated, EnablePlayerControls
10 |
20 | SetObjectiveCompleted, SetObjectiveDisplayed, Unlock
30 | SetObjectiveCompleted, SetObjectiveDisplayed
40 | SetObjectiveCompleted, SetObjectiveDisplayed, Disable
50 | SetObjectiveCompleted, SetObjectiveDisplayed, Disable
200[Complete] | StopQuest DLC03BS1 , RewardXP 1300 , AddAchievement, SetStage DLC03BS2 10
```
```
# DLC03BS2
1L | SetStage MQ05 85, additem
10 | SetObjectiveDisplayed
20 | SetObjectiveCompleted, SetObjectiveDisplayed, Unlock, enable
30 | SetObjectiveCompleted, SetObjectiveDisplayed, Enable, Disable
40 | SetObjectiveCompleted, SetObjectiveDisplayed, unlock
50 | SetObjectiveCompleted, SetObjectiveDisplayed
200[Complete] | Unlock, ShowMap, SetObjectiveCompleted, GetStageDone, StopQuest DLC03BS2 , StartQuest DLC03BS3 , SetObjectiveDisplayed, RewardXP 1400 , Addachievement
```
```
# DLC03BS3
0 | StartQuest DLC03BS3 , SetObjectiveDisplayed, Unlock
200[Complete] | SetQuestObject, StopQuest DLC03BS3 , StartQuest DLC03PostQuest , EnablePlayerControls, RewardXP 1500 , Addachievement, CompleteAllObjectives
```
