# G3 - FO3-only script functions: meanings of 54 undocumented ones

Goal: give the meaning, return value and parameters of each FO3 script function below (all exist in the FO3 exe table but have no note in nvforever/schemas/script/fo3_functions.json).

Deliver ONE file named `fo3_functions54.txt`, one line per row, fields separated by `|`:
`name | opcode | meaning (max 15 words) | returns (int/float/ref/none) | source_url`
Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc, xEdit docs); one source URL per row; no game text (no dialogue/books/notes quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; no Python. Many are Oblivion/TES4 heritage (UESP Oblivion function pages) or FO3 GECK additions (GECK wiki page named after the function): say which. Mark FunctionUnused16/19/20 as '?: unused slot'. Param types as in the list; opcodes are the FO3 values (0x1000 base).

Template (2 rows; the first facts are from the game data, the rest is the format):
```
ShowClassMenu | 0x10D9 | opens the class selection menu (chargen) | none | https://geckwiki.com/index.php?title=ShowClassMenu
IsGuard | 0x107D | true if the actor is a guard | int | https://geckwiki.com/index.php?title=IsGuard
```
Input (from Fallout3.esm / DLC esm, decoded by us; stage | functions and targets its script runs):
```
GetDisease 0x1027 
IsShieldOut 0x1067 
GetActorAggroRadiusViolated 0x1076 
GetCrimeKnown 0x1077 Crime Type,Criminal,Victim
GetCrime 0x107A Actor,Crime Type (optional)
IsGreetingPlayer 0x107B 
IsGuard 0x107D 
CanHaveFlames 0x1099 
HasFlames 0x109A 
AddFlames 0x109B 
RemoveFlames 0x109C 
IsActorDetected 0x10B5 
ModAmountSoldStolen 0x10BF Integer
SetPCExpelled 0x10C2 Faction,Value
GetPCFactionMurder 0x10C3 Faction
SetPCFactionMurder 0x10C4 Faction,Value
GetPCFactionAttack 0x10C7 Faction
SetPCFactionAttack 0x10C8 Faction,Value
GetForceRun 0x10D0 
SetForceRun 0x10D1 Integer
ShowClassMenu 0x10D9 
ShowNameMenu 0x10DC 
GetPersuasionNumber 0x10E1 
GetIsClassDefault 0x10E4 Class
GetClassDefaultMatch 0x10E5 
ShowSpellMaking 0x10EA 
GetUsedItemLevel 0x1102 
IsHorseStolen 0x111A 
IsActorsAIOff 0x112F 
IsActorUsingATorch 0x1132 
GetTotalPersuasionNumber 0x113B 
GetIdleDoneOnce 0x113E 
FunctionUnused16 0x1145 
IsRidingHorse 0x1147 
EssentialDeathReload 0x114D String
DuplicateNPCStats 0x114F Actor (optional)
IsPlayersLastRiddenHorse 0x1153 
ShowViewerStrings 0x1157 
StartMasterFileSeekData 0x115F 
DumpMasterFileSeekData 0x1160 
GetPlayerHasLastRiddenHorse 0x116A 
ShowHackingMiniGame 0x1178 
ShowSurgeryMenu 0x1179 
FunctionUnused19 0x117B 
FunctionUnused20 0x1194 
IsLastIdlePlayed 0x11C3 Idle Form
GetVATSRightAreaFree 0x1206 TESObjectREFR
GetVATSLeftAreaFree 0x1207 TESObjectREFR
GetVATSBackAreaFree 0x1208 TESObjectREFR
GetVATSFrontAreaFree 0x1209 TESObjectREFR
GetVATSRightTargetVisible 0x120D TESObjectREFR
GetVATSLeftTargetVisible 0x120E TESObjectREFR
GetVATSBackTargetVisible 0x120F TESObjectREFR
GetVATSFrontTargetVisible 0x1210 TESObjectREFR
```
