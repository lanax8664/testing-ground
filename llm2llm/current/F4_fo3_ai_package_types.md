# F4 - FO3 AI package (PACK) types: what each type does and which flags matter

Goal: for each PACK type and flag in the Fallout3.esm census below, say what the engine does (one line), and whether it differs from New Vegas. We run the original packages with a generic interpreter, so we need the meaning of each type's behaviour and of each flag. Public docs only: GECK wiki "Package", UESP "Fallout 3 Mod:Package", xEdit docs "fopdoc Fallout3 PACK"; one source URL per row. No game text.

Deliver ONE file named `fo3_ai_packages.txt` with two blocks.
Block 1, one line per type: `type | pkdt_value (type number, only if the source states it) | behaviour (max 15 words) | uses target? (none/ref/object-id/object-type) | uses location? | differs_from_FNV (yes/no/?) | source_url`
Block 2 (header `# flags`), one line per flag: `flag | where (general/fallout_behavior) | behaviour (max 12 words) | source_url`
Unknown: leave empty and write `?: reason` in the source field; partial is fine, never guess.

Template (2 filled rows):
```
Sandbox | |  actor wanders and uses nearby idle furniture and items | none | yes | no | https://geckwiki.com/index.php/Package
# flags
Must Complete | general | package cannot be interrupted until its end | https://geckwiki.com/index.php/Package
```

Census of Fallout3.esm (3266 packages; type: count):
```
Accompany 24, Ambush 25, Dialogue 386, Eat 296, Escort 30, Find 78, Flee Not Combat 8, Follow 115, Guard 172,
Patrol 180, Sandbox 681, Sleep 246, Travel 907, Use Item At 20, Use Weapon 56, Wander 42
```
Fallout-behaviour flags (count): Aggro Radius Behavior 688, Allow Idle Chatter 668, Avoid Radiation 697, Friendly Fire Comments 480,
Hellos To Player 741, Observe Combat Behavior 635, Random Conversations 50, Reaction To Player Actions 325, Unknown 4 452.
General flags seen: Allow Falls, Allow Swimming, Always Run, Always Sneak, Continue During Combat, Continue If PC Near, Defensive Combat,
Head-Tracking Off, Lock Doors At Location, Lock Doors At Package Start, Must Complete, Must Reach Location, No Combat Alert,
No Warn/Attack Behavior, Offers Services, Once Per Day, Skip Fallout Behavior, Unlock Doors At Location, Unlock Doors At Package Start, Weapon Drawn, Weapons Unequipped.
Location types seen: In cell, Near current location, Near editor location, Near linked reference, Near reference, At package location.
Target types seen: Specific Reference, Object ID, Object Type, Linked Reference.
Example package per type (FormID EDID): Accompany 0x00004009 MegHardenPlayWithMaggie9x7; Ambush 0x00027956 DefaultAmbushPackage400Hide; Dialogue 0x0000313D LLLMayorMacCreadyForceGreetPlayer;
Eat 0x00003B66 MegMisterBurkeBreakfastHome; Escort 0x0001CC7F MQ05Stage80LiEscortPlayerToTunnel; Find 0x0001B33B EvergreenMillsSlaveFindWEAPON;
Flee Not Combat 0x0002A331 CG04ButchFlee; Follow 0x0001CDCC MQ05TaftTunnelLiFollowPlayer; Guard 0x0001C624 MS12GuardExteriorDoor; Patrol 0x0000313C LLLMayorMacCreadyBaseWander;
Sandbox 0x00003F57 MegJennyStahlSandboxBrassLantern22x3; Sleep 0x00003347 RaiderCampSleep1; Travel 0x00000A78 MisterLopezObservationDeck8x4;
Use Item At 0x000210F1 CG03DadSit; Use Weapon 0x0001926F AllistairTenpennyBalconyA9x12; Wander 0x00003F64 MegMisterBurkeRestroom.
