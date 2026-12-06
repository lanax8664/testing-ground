# G7 - FO3 side quests MS06, MS08, MS13 (Rivet City / Tenpenny area): what gates each stage

Goal: for each listed stage say what the player must do or have for the stage to be set (item, faction, karma, other quest stage), so the generic quest runner gates side quests like the original; plus how the quest is first offered.

Deliver ONE file named `fo3_side_gating.txt`, one line per row, fields separated by `|`:
`quest_edid | stage | meaning (max 10 words) | gate (max 12 words) | source_url`
Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc, xEdit docs); one source URL per row; no game text (no dialogue/books/notes quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; no Python. Quests: MS06 Head of State 0x00014E99, MS08 The Replicated Man 0x00014E9B, MS13 Strictly Business 0x00014EA0; HD02 My House in Tenpenny Tower 0x0007B234 has stages 0 and 100 only (give the purchase gate). RewardKarma values are real. [C] complete, [F] fail.

Template (2 rows; the first facts are from the game data, the rest is the format):
```
MS06 | 100 | quest complete, karma +400, 300 XP | (helper fills) | https://fallout.fandom.com/wiki/Head_of_State
MS06 | 110 | quest complete, karma -400, 300 XP | (helper fills) | https://fallout.fandom.com/wiki/Head_of_State
```
Input (from Fallout3.esm / DLC esm, decoded by us; stage | functions and targets its script runs):
```
# 0x00014E99 MS06
5 | Enable, SetObjectiveCompleted, SetObjectiveDisplayed, ShowMap
10 | AddItem, Enable, SetFactionRank
12 | 
15 | SetObjectiveDisplayed, ShowMap
25 | RemoveItem, SetObjectiveCompleted, SetObjectiveDisplayed
30 | AddScriptPackage, SetObjectiveCompleted
50 | SetActorFullName, SetObjectiveDisplayed
60 | AddItem, SetAlly, SetObjectiveCompleted
100[C] | CompleteAllObjectives, Enable, RewardKarma 400, RewardXP 300, StartQuest MS06Fin, StopQuest MS06, addachievement 19
110[C] | CompleteAllObjectives, Enable, RewardKarma -400, RewardXP 300, SetAlly, SetObjectiveCompleted, StartQuest MS06Fin, StopQuest MS06, addachievement 19
200[F] | CompleteAllObjectives, Enable, ShowMessage, StopQuest MS06
# 0x00014E9B MS08
1 | addNote, setStage MS08 20, setStage MS08 4, showMessage
2 | setStage MS08 3, setStage MS08 4
3 | SetObjectiveDisplayed
4 | enable, evp
5 | SetObjectiveDisplayed
10 | SetObjectiveCompleted, SetObjectiveDisplayed, addNote
15 | SetObjectiveDisplayed, addItem
20 | SetObjectiveCompleted, SetObjectiveDisplayed
100 | SetObjectiveCompleted, SetObjectiveDisplayed
200[C] | SetEssential, removeNote, setQuestobject, stopquest MS08
# 0x00014EA0 MS13
1 | SetObjectiveDisplayed
10 | AddToFaction, RemoveFromFaction, SetObjectiveCompleted, rewardXP 75, setstage MS13 15
11 | setStage MS13 250
15 | setstage MS13 200
20 | AddToFaction, RemoveFromFaction, SetObjectiveCompleted, rewardXP 75, setstage MS13 25
21 | setStage MS13 250
25 | setstage MS13 200
30 | AddToFaction, RemoveFromFaction, SetObjectiveCompleted, rewardXP 75, setstage MS13 35
31 | setStage MS13 250
35 | setstage MS13 200
40 | AddToFaction, RemoveFromFaction, SetObjectiveCompleted, rewardXP 75, setstage MS13 45
41 | setStage MS13 250
45 | setstage MS13 200
100 | 
200[F] | 
240 | additem
250[F] | CompleteAllObjectives, showMessage
# 0x0007B234 HD02
0 | 
100 | 
```
