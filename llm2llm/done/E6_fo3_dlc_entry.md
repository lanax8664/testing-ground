# Request E6 - How each Fallout 3 DLC is entered (quest, stage, worldspace, marker/door) (re-ask of D5, new id)

Goal: for the 5 DLCs, state the entry flow: which quest and stage unlock it, which worldspace you arrive in, which map marker / door / teleport brings you there. We give the REAL IDs from the DLC ESMs; you choose among them and cite sources.
Deliverable: ONE file `dlc_entry.toml` (TOML only, no Python). Use ONLY editor IDs listed below (a name not in our lists must be put in a `candidate_unlisted` field, not in the ID fields). If you do not know a field, leave it "" and fill `reason`; never guess a stage number. Cite a source URL per DLC (GECK wiki, UESP/Fallout wiki DLC pages, xEdit fopdoc). No dialogue/book text.

## Output TEMPLATE (2 filled example tables)
```toml
format = "fo3.dlc.entrypoints/1"
[dlc.the_pitt]
esm = "ThePitt.esm"
trigger = "radio signal after Vault 101 exit / Wasteland (state which)"
trigger_quest_edid = "DLC01Quest01"      # from QUST list
trigger_stage = 10                        # stage that starts the entry; "" if unknown
entry_worldspace_edid = "DLC01PittWorld"  # from WRLD list
entry_marker = "map marker / door / teleport name or EDID, from sources"
entry_marker_is_edid = false              # true only if the EDID is in our lists
unsure = false
reason = ""
sources = ["https://..."]
[dlc.mothership_zeta]
esm = "Zeta.esm"
trigger = "..."
trigger_quest_edid = "DLC05MZ1"
trigger_stage = ""
entry_worldspace_edid = ""
entry_marker = ""
entry_marker_is_edid = false
unsure = true
reason = "no source gives the stage; Zeta adds no WRLD (cells in Wasteland)"
sources = []
```

## Our current guess (stages UNCHECKED; confirm or correct)
Anchorage DLC02OA1 stage 10; Pitt DLC01Quest01 stage 10; Broken Steel MQ11 stage 60 (variants 60/61/65); Point Lookout DLC04MQ01 stage 10; Zeta DLC05MZ1 stage 10.

## DATA (low-6-hex FormID inside each DLC; "Wasteland"=0x00003C belongs to Fallout3.esm)
Anchorage.esm  QUST: DLC02AnchorageCreatorQuest=000801 DLC02LD=000803 DLC02OA1=0009BE DLC02OA2=0009BF DLC02OA3=0009C0 DLC02OA4=0014F6 DLC02OAFin=002233 DLC02RadioOutcast=0013FA DLC02StrikeTeam=002D0A DLC02StrikeTeamOff=00BA28
Anchorage.esm  WRLD: DLC02AnchorageBattle=000E28 DLC02BaileysCrossroads=000804 DLC02ChineseHQ=00161B DLC02Glacier=000BF2 DLC02Overlook=000E27 tLandscapeDUPLICATE000=0020D7 tLandscapeDUPLICATE001=002D89
ThePitt.esm    QUST: DLC01GuardTest=000F32 DLC01Quest01=00108C DLC01Quest01Radio=0021F2 DLC01Quest02=00108B DLC01Quest03=00108D DLC01Quest03fin=007353
ThePitt.esm    WRLD: DLC01FXWorldSpace=00B480 DLC01Haven=0011AA DLC01MarketSquare=000D91 DLC01PittWorld=0008C0 DLC01Raidertime=00A395 DLC01SteelMillExterior=0011A9 DLC01TestHiuLaiWorld=0028EE DLC01TestTrog=002BE2 DLC01tFredWorld=000F0C
BrokenSteel.esm QUST: DLC03BS00=00837B DLC03BS1=000802 DLC03BS2=000AFD DLC03BS3=0011AD DLC03CreatorQuest=000801 DLC03EnclaveBase=006231 DLC03Encounters=0011AB DLC03NQlvl=0027F4 DLC03PostQuest=008C72 DLC03WQ=003853 DLC03WQ01=003B42 DLC03WQ01Fin=006B28 DLC03WQ02=003B67 DLC03WQ03=004C75 DLC03WQFunctions=005C28 DLC03WQSick=008248 (also edits base-game MQ11/MQA/MS11)
BrokenSteel.esm WRLD: DLC03AdamsAFB=000803 DLC03CitadelWorld=001B65 DLC03RelayStation=000B0D
PointLookout.esm QUST: DLC04AchievementQuest=0103A1 DLC04MQ01=005846 DLC04MQ02=005847 DLC04MQ02LD=0035BF DLC04MQ03=005848 DLC04MQ04=005849 DLC04MQ05a=00584A DLC04MQ05b=00584B DLC04MQCompletedFunctionQuest=00EE15 DLC04MQPQ=008335 DLC04MuckBubbleQuest=012C64
PointLookout.esm WRLD: DLC4Bog=00A88C DLC4Pointlookout=000802
Zeta.esm QUST: DLC05AlienBroadcast=003E39 DLC05AlienTechFunctions=005CC2 DLC05Asm=003392 DLC05BridgeLD=004E40 DLC05CoreScene=006E2B DLC05CreatorQuest=000801 DLC05CryoQ=003CB8 DLC05DeathRayQ=0049FA DLC05ExLab=00CAD4 DLC05HQ=0041CC DLC05MZ1=000802 DLC05MZ2=000803 DLC05MZ3=000804 DLC05Post=00A752 DLC05SamuraiScenes=007D27 DLC05SpaceWalkQ=00422E DLC05SteamworksLD=00424A
Zeta.esm WRLD: (none of its own)
Known cells (from our table): DLC02VSS01, DLC02Start, DLC01AmbushStart, CitadelBRing, DLC03AdamsAFBStart, PointLookoutStart, DLC05HoldingCells
