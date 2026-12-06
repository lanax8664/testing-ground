# H4 - Point Lookout main quest chain stages

Goal: give the meaning of every stage of the Point Lookout main quests (PointLookout.esm: DLC04MQ01 0x01005846, MQ02 0x01005847, MQ03 0x01005848, MQ04 0x01005849, MQ05a 0x0100584A, MQ05b 0x0100584B) so the add-on runner can log and test each stage.

Deliver ONE file named `fo3_lookout_stages.txt`, one row per stage, fields separated by `|`:
`quest_edid | stage | meaning (max 12 words) | what_sets_it (max 12 words) | source_url`

Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc); one source URL per row; no game text (no dialogue, no log or objective quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; empty file with a reason is allowed. Free-form quests (DLC04FF01-06) are not asked.
The stage list below is decoded from the real ESMs by us (`stage[C]` = the stage completes the quest; after `|` is the stage's result script, first 130 chars, game code only). Your job is only the meaning of each stage in the quest's story and what sets it.

Template (2 rows; facts from the data, the URLs are the format):
```
DLC04MQ01 | (helper fills) | (helper fills) | (helper fills) | (helper fills)
DLC04MQ05b | (helper fills) | (helper fills) | (helper fills) | (helper fills)
```
Input:
```
# 0x01005846 DLC04MQ01
0 | 
10 | showMessage DLC04StartMessage; player.addnote DLC04StartNote; setObjectiveDisplayed DLC04MQ01 10 1; ShowMap DLC04RiverboatLandingM
20 | set DLC04MQ01.NadineSearch to 1; player.addnote DLC04catherineMessage; ;setObjectiveDisplayed DLC04MQ01 20 1
30 | setObjectiveCompleted DLC04MQ01 10 1; setObjectiveDisplayed DLC04MQ01 30 1
50 | setObjectiveCompleted DLC04MQ01 30 1; setObjectiveDisplayed DLC04MQ01 50 1
100 | ;Called from DLC04DuchessBedActivator; player.moveto DLC04LookoutLandingMarkerREF; DLC04TobarREF.moveto DLC04TobarWelcomeMarker; s
120 | set DLC04MQ01.Welcome to 1; setObjectiveCompleted DLC04MQ01 100 1; setObjectiveDisplayed DLC04MQ01 120 1
130 | DLC04Speaker1REF.setTalkingActivatorActor DLC04DesmondREF; setObjectiveCompleted DLC04MQ01 120 1; setObjectiveDisplayed DLC04MQ01 
140 | setObjectiveCompleted DLC04MQ01 120 1; setObjectiveDisplayed DLC04MQ01 130 1
150 | setObjectiveCompleted DLC04MQ01 120 1; setStage DLC04MQ02LD 10
160 | setObjectiveDisplayed DLC04MQ01 160 1
165 | setObjectiveCompleted DLC04MQ01 160 1; setObjectiveDisplayed DLC04MQ01 165 1
170 | setObjectiveCompleted DLC04MQ01 165 1; setObjectiveDisplayed DLC04MQ01 170 1
190 | SetObjectiveCompleted DLC04MQ01 130 1; setObjectiveCompleted DLC04MQ01 170 1; SetObjectiveDisplayed DLC04MQ01 190 1; Setstage DLC0
200[C] | SetObjectiveCompleted DLC04MQ01 190 1; CompleteAllObjectives DLC04MQ01; stopQuest DLC04MQ01; startQuest DLC04MQ02; stopQuest DLC04
# 0x01005847 DLC04MQ02
0 | 
5 | setObjectiveDisplayed DLC04MQ02 5 1
10 | setObjectiveCompleted DLC04MQ02 5 1; setObjectiveDisplayed DLC04MQ02 10 1
50 | setObjectiveCompleted DLC04MQ02 10 1; setObjectiveDisplayed DLC04MQ02 100 1; setObjectiveCompleted DLC04MQ02 5 1; ; ;Enable access
150 | ;DisablePlayerControls 0 1 1 0 0 0 0; setObjectiveCompleted DLC04MQ02 100 1; setObjectiveDisplayed DLC04MQ02 150 1; player.additem
180 | ;Hallucination end; EnablePlayerControls 1 1 1 1 1 1 1; player.additem dlc04headscar 1 1; player.equipItem DLC04Headscar 1 1; DLC0
190 | 
200[C] | CompleteAllObjectives DLC04MQ02; startQuest DLC04MQ03; setStage DLC04MQ03 10; setObjectiveCompleted DLC04MQ02 150 1; stopQuest DLC
# 0x01005848 DLC04MQ03
0 | 
10 | setObjectiveDisplayed DLC04MQ03 10 1; DLC04JacksonREF.moveto DLC04JacksonConversationFurnitureREF; ;UNLOCK DOOR TO CATHEDRAL; ;UNL
50 | set DLC04mq03.LeaderLocation to 1; setobjectivecompleted dlc04mq03 10 1; setobjectivedisplayed dlc04mq03 30 1; player.additem DLC0
80 | setobjectivecompleted dlc04mq03 30 1; setobjectivedisplayed dlc04mq03 50 1
100 | DLC04JacksonREF.say DLC04Scene1; DLC04SeaCaveLadderREF.unlock
110 | DLC04TheBrainHoloREF.say DLC04Scene2 1 DLC04TheBrainNPC 1; DLC04SeaCaveBrainREF.say DLC04Scene2
112 | DLC04JacksonREF.say DLC04Scene3
114 | DLC04TheBrainHoloREF.say DLC04Scene4 1 DLC04TheBrainNPC 1; DLC04SeaCaveBrainREF.say DLC04Scene4
116 | DLC04JacksonREF.say DLC04Scene5
118 | DLC04TheBrainHoloREF.say DLC04Scene6 1 DLC04TheBrainNPC 1; DLC04SeaCaveBrainREF.say DLC04Scene6
120 | DLC04JacksonREF.say DLC04Scene7
130 | DLC04JacksonREF.evp
150 | setObjectiveCompleted DLC04MQ03 10 1; setobjectivedisplayed dlc04mq03 30 0; setObjectiveDisplayed DLC04MQ03 50 1; setObjectiveComp
155 | setObjectiveCompleted DLC04MQ03 10 1; setObjectiveCompleted DLC04MQ03 50 1; setObjectiveDisplayed DLC04MQ03 150 1; setobjectivedis
190 | 
200[C] | DLC04TheBrainHoloOffREF.enable 0; CompleteAllObjectives DLC04MQ03; startQuest DLC04MQ04; setStage DLC04MQ04 10; stopQuest DLC04MQ0
# 0x01005849 DLC04MQ04
0 | setstage DLC04MQ04 10; DLC01DemondDog01REF.Enable; Player.MoveTo DLC04MQ04TestMoveMarker; ; StopQuest DLC04MQ02LD
10 | SetObjectiveDisplayed DLC04MQ04 10 1
20 | SetObjectiveCompleted DLC04MQ04 10 1; SetObjectiveDisplayed DLC04MQ04 20 1; DLC04TheBrainHoloREF.disable
25 | SetObjectiveDisplayed DLC04MQ04 20 0; SetObjectiveDisplayed DLC04MQ04 25 1
99 | ;Player has installed the Jammer; ; Set DLC04MQ04.PlayerInstalledJammer to 1
100 | ;Player has started the Ferris wheel.; ; Set DLC04TheBrainBoardwalkREF.BrainTalkJammerInstalled to 1; Set DLC04TheBrainBoardwalkRE
101 | ;Player has destroyed the jammer; ; Set DLC04TheBrainBoardwalkREF.BrainTalkJammerDestroyed to 1; Set DLC04TheBrainBoardwalkREF.Lin
200[C] | ;Player sided with Brain; SetStage DLC04MQ05b 10; ; CompleteAllObjectives DLC04MQ04; RewardXP 300; StopQuest DLC04MQ04
# 0x0100584A DLC04MQ05a
0 | SetStage DLC04MQ05a 10; Set DLC04MQ04.PlayerInstalledJammer to 1; DLC04MansionParentMarker.Disable; Player.Moveto DLC04MansionPare
10 | SetObjectiveDisplayed DLC04MQ05a 10 1; DLC04DesmondREF.MoveTo DLC04MS05aDesmendWaitForPlayerLighthouseDUPLICATE000; DLC04DesmondRE
15 | ;Desmond waiting for player's goahead; ; SetObjectiveCompleted DLC04MQ05a 10 1; SetObjectiveDisplayed DLC04MQ05a 15 1
50 | ;Desmond running to Brain chamber.; ; DLC04LighthouseMirelurkParentREF.Disable; SetObjectiveCompleted DLC04MQ05a 10 1; SetObjectiv
75 | ;Player has entered the room with Desmond and The Brain; ; SetObjectiveCompleted DLC04MQ05a 50 1; SetObjectiveDisplayed DLC04MQ05a
99 | ;Player has not spoken to the brain, can now make choice.; ; SetObjectiveDisplayed DLC04MQ05a 75 0; SetObjectiveDisplayed DLC04MQ0
100 | ;Player has spoken to the Brain, must make choice; ; SetObjectiveDisplayed DLC04MQ05a 75 0; SetObjectiveDisplayed DLC04MQ05a 76 1;
101 | ;Player has chosen to kill Desmond; ; SetObjectiveDisplayed DLC04MQ05a 75 0; SetObjectiveDisplayed DLC04MQ05a 100 0; SetObjectiveD
102 | ;Player chose to kill Brain; ; SetEssential DLC04Desmond 1; ; SetObjectiveDisplayed DLC04MQ05a 75 0; SetObjectiveDisplayed DLC04MQ
150 | ;Player has killed Desmond, must talk to Brain; ; DLC04TheBrainRef.SetDestroyed 0; SetObjectiveDisplayed DLC04MQ05a 100 0; SetObje
175 | ;Player must kill betraying Brain; ; SetObjectiveCompleted DLC04MQ05a 150 1; SetObjectiveDisplayed DLC04MQ05a 175 1
180 | ;Player attacked brain without killing Desmond; ; SetObjectiveDisplayed DLC04MQ05a 100 0; SetObjectiveDisplayed DLC04MQ05a 175 1
200[C] | ;Brain is dead, Desmond is alive; StopQuest DLC04MQ05b; ; Set DLC04DesmondREF.TalkToBrain to -1; DLC04MQ05BrainDoor.Unlock; DLC04L
201[C] | ;Both Brain and Desmond are dead; StopQuest DLC04MQ05b; ; DLC04MQ05BrainDoor.Unlock; DLC04MQ05RewardDoor.Unlock; DLC04LabEscapeHat
# 0x0100584B DLC04MQ05b
0 | StopQuest DLC04MQ01; SetStage DLC04MQ05b 10; Set DLC04MQ04.PlayerDestroyedJammer to 1; DLC04MansionParentMarker.Disable; Player.Mo
10 | SetObjectiveDisplayed DLC04MQ05b 10 1; DLC04DesmondREF.MoveTo DLC04MQ05bDesmondST50Marker; DLC04DesmondREF.evp; DLC04DesmondREF.Ad
50 | ;Player is in Light House, making his way to Desmond.; ; SetObjectiveCompleted DLC04MQ05b 10 1; SetObjectiveDisplayed DLC04MQ05b 5
100 | ;Player has spoken to Desmond, must make choice; ; SetObjectiveCompleted DLC04MQ05b 50 1; SetObjectiveDisplayed DLC04MQ05b 100 1
125 | ;Player chose to kill Desmond.; ; SetObjectiveDisplayed DLC04MQ05b 100 0; SetObjectiveDisplayed DLC04MQ05b 125 1
150 | ;Player has killed Desmond, must talk to Brain; ; DLC04TheBrainREF.SayTo Player DLC04MQ05BrainComeTalk 1 1; DLC04TheBrainRef.SetDe
175 | ;Player attacked brain without killing Desmond; ; SetObjectiveDisplayed DLC04MQ05b 150 0; ; if ( GetObjectiveDisplayed DLC04MQ05b 
180 | ;Desmond is dead. Brain has betrayed player.; ; SetObjectiveCompleted DLC04MQ05b 150 1; SetObjectiveDisplayed DLC04MQ05b 180 1; 
185 | ;Player killed Brain. Desmond is alive. Player must talk to Desmond.; ; DLC04TheBrainREF.SayTo Player DLC04MQ05BrainDeath 1 1; Set
200[C] | ;Brain is dead, Desmond is alive; StopQuest DLC04MQ05a; ; DLC04DesmondREF.RemoveItem DLC04MQ05AccessCard 1; Player.RemoveItem DLC0
201[C] | ;Both Brain and Desmond are dead; StopQuest DLC04MQ05a; ; DLC04DesmondREF.RemoveItem DLC04MQ05AccessCard 1; Player.RemoveItem DLC0
```
