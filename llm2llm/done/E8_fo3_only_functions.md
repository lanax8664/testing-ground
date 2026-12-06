# E8 — Fallout 3 script functions that New Vegas does not have: what they return and do

**Goal:** for each of the 117 Fallout 3 script functions listed below, say what it returns and what it does in vanilla Fallout 3, with a source link.

You do not need any files or repository access: the full list is below. It was read from the original Fallout3.exe, so the names and opcodes are correct; do not add, remove or rename functions.

## Deliver one file: `fo3_only_functions.txt`
Plain text, one line per function, in the same order as the input, pipe-separated:

```
opcode | name | returns | used_in_vanilla | what_it_does | source
```
- `returns`: one of `void`, `int`, `float`, `ref`, `bool`, or empty if unknown.
- `used_in_vanilla`: `yes`, `no` (leftover from Oblivion, not used by FO3 content), or `unknown`.
- `what_it_does`: one short sentence, your own words.
- `source`: a URL (GECK wiki https://geckwiki.com, UESP, Fallout wiki, xEdit source). If you have no source, leave `what_it_does` and `source` empty and write `unknown` in `used_in_vanilla`. Partial answers are fine; do not guess.

Example lines (format only):
```
0x101E | Cast | void | yes | The calling reference casts the given spell/actor effect on the target reference. | https://geckwiki.com/index.php?title=Cast
0x1027 | GetDisease | int | no | Oblivion leftover; returns whether the actor has a disease. | https://geckwiki.com/index.php?title=GetDisease
```
(Check those two yourself too; they are examples of the format, not verified answers.)

## Input: opcode | name | alias | parameter types
```
0x1011 | SetAtStart |  | 
0x1014 | LoopGroup |  | Animation Group,Integer,Flags
0x1015 | SkipAnim |  | 
0x101E | Cast |  | Magic Item,ObjectReferenceID
0x1027 | GetDisease |  | 
0x104E | StreamMusic |  | String
0x1067 | IsShieldOut |  | 
0x1076 | GetActorAggroRadiusViolated |  | 
0x1077 | GetCrimeKnown |  | Crime Type,Criminal,Victim
0x107A | GetCrime |  | Actor,Crime Type (optional)
0x107B | IsGreetingPlayer |  | 
0x107D | IsGuard |  | 
0x108A | ModFactionRank |  | Faction,Value
0x1099 | CanHaveFlames |  | 
0x109A | HasFlames |  | 
0x109B | AddFlames |  | 
0x109C | RemoveFlames |  | 
0x109E | MoveToMarker | MoveTo | ObjectReferenceID,Float (Optional),Float (Optional),Float (Optional)
0x10A4 | SetSize | CSize | Float
0x10A7 | GetFactionReaction |  | Faction,Faction
0x10A9 | ModFactionReaction |  | Faction,Faction,Value
0x10B3 | SelectPlayerSpell | spspell | Spell Item
0x10B5 | IsActorDetected |  | 
0x10BF | ModAmountSoldStolen |  | Integer
0x10C2 | SetPCExpelled |  | Faction,Value
0x10C3 | GetPCFactionMurder |  | Faction
0x10C4 | SetPCFactionMurder |  | Faction,Value
0x10C7 | GetPCFactionAttack |  | Faction
0x10C8 | SetPCFactionAttack |  | Faction,Value
0x10D0 | GetForceRun |  | 
0x10D1 | SetForceRun |  | Integer
0x10D4 | AdvancePCSkill | AdvSkill | Actor Value,Amount
0x10D5 | AdvancePCLevel | AdvLevel | 
0x10D8 | SetDefaultOpen |  | Integer
0x10D9 | ShowClassMenu |  | 
0x10DC | ShowNameMenu |  | 
0x10E1 | GetPersuasionNumber |  | 
0x10E4 | GetIsClassDefault |  | Class
0x10E5 | GetClassDefaultMatch |  | 
0x10E9 | GetPackageTarget |  | 
0x10EA | ShowSpellMaking |  | 
0x10F0 | SetClass |  | Class
0x1102 | GetUsedItemLevel |  | 
0x1105 | ForceTakeCover | TakeCover | Actor,Value
0x1106 | ModBarterGold |  | Integer
0x1107 | SetBarterGold |  | Integer
0x1108 | GetBarterGold |  | 
0x110F | ModPCSkill | ModPCS | Actor Value,Amount
0x1110 | ModPCAttribute | ModPCA | Actor Value,Amount
0x111A | IsHorseStolen |  | 
0x1124 | PlayMagicEffectVisuals | PME | Magic Effect,Time(optional)
0x1126 | StopMagicEffectVisuals | SME | Magic Effect
0x112A | EnableLinkedPathPoints |  | 
0x112B | DisableLinkedPathPoints |  | 
0x112E | ToggleActorsAI |  | 
0x112F | IsActorsAIOff |  | 
0x1132 | IsActorUsingATorch |  | 
0x1134 | ResetFallDamageTimer |  | 
0x113B | GetTotalPersuasionNumber |  | 
0x113D | ModScale |  | Float
0x113E | GetIdleDoneOnce |  | 
0x113F | KillAllActors | killall | Actor (optional)
0x1140 | GetNoRumors |  | 
0x1141 | SetNoRumors |  | Integer
0x1143 | WhichServiceMenu |  | 
0x1145 | FunctionUnused16 |  | 
0x1147 | IsRidingHorse |  | 
0x114B | DuplicateAllItems |  | Container (optional),Ownership Added (optional)
0x114D | EssentialDeathReload |  | String
0x114E | SetShowQuestItems |  | Integer
0x114F | DuplicateNPCStats |  | Actor (optional)
0x1153 | IsPlayersLastRiddenHorse |  | 
0x1154 | SetActorRefraction | sar | Float
0x1156 | SetRigidBodyMass |  | Float
0x1157 | ShowViewerStrings | svs | 
0x115F | StartMasterFileSeekData |  | 
0x1160 | DumpMasterFileSeekData |  | 
0x1164 | ShowDialogSubtitles |  | Integer (Optional)
0x116A | GetPlayerHasLastRiddenHorse |  | 
0x1178 | ShowHackingMiniGame | shmg | 
0x1179 | ShowSurgeryMenu | ssmg | 
0x117B | FunctionUnused19 | unused | 
0x1183 | TriggerHUDShudder | hudsh | Float (Optional),Float (Optional),Float (Optional),Float (Optional)
0x1185 | ShowComputersInterface | sci | 
0x1194 | FunctionUnused20 |  | 
0x1195 | FriendDispositionBoost |  | 
0x1197 | ShowChargenMenu | scgm | 
0x119D | EvaluateSpellConditions | esc | 
0x119E | ToggleMotionBlur | tmb | 
0x11A6 | SetImageSpace |  | ImageSpace
0x11A9 | DisableAllActors | DisAA | 
0x11AA | GetIsFormType |  | String
0x11B0 | SetAudioMultithreading | SAM | Integer
0x11B2 | ShowChargenMenuParams | scgmp | Integer,Integer,Integer
0x11B8 | RemoveMerchantContainer |  | 
0x11BD | PlaceAtMeHealthPercent |  | ObjectID,Health Percent,Count,Distance,Direction
0x11C3 | IsLastIdlePlayed |  | Idle Form
0x11CF | GetPlayerGrabbedRef |  | 
0x11D3 | ShowLockpickMenu | slpm | Integer (Optional)
0x11E8 | ShowSPECIALBookMenu | ssbm | 
0x11F9 | ShowChargenMenuModValues | scgmod | Integer,Integer,Integer
0x1206 | GetVATSRightAreaFree |  | TESObjectREFR
0x1207 | GetVATSLeftAreaFree |  | TESObjectREFR
0x1208 | GetVATSBackAreaFree |  | TESObjectREFR
0x1209 | GetVATSFrontAreaFree |  | TESObjectREFR
0x120D | GetVATSRightTargetVisible |  | TESObjectREFR
0x120E | GetVATSLeftTargetVisible |  | TESObjectREFR
0x120F | GetVATSBackTargetVisible |  | TESObjectREFR
0x1210 | GetVATSFrontTargetVisible |  | TESObjectREFR
0x1216 | ShowLockpickMenuDebug | slpmd | Integer (Optional)
0x121C | Sin |  | Float,Int(optional)
0x121D | Cos |  | Float,Int(optional)
0x121E | Tan |  | Float,Int(optional)
0x1220 | Log |  | Float,Float(optional)
0x122A | ShowQuestStages | SQS | Quest
0x1234 | AddNPCToLeveledList |  | Leveled Character,NPC or Leveled Character,Level
0x1235 | AddCreatureToLeveledList |  | Leveled Creature,Creature or Leveled Creature,Level
```
