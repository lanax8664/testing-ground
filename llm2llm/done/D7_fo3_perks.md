# D7 - FO3 perks: ranks and level requirements (TOML)

Goal: for each real Fallout 3 perk below, tell us ranks, minimum level, other requirement and kind, from public docs (UESP "Fallout 3:Perks", Fallout wiki). Do NOT change or invent IDs; we give them. No flavour/description text.

Deliver ONE file named `fo3_perks.toml`. Unknown field: leave `""`/0 and put the reason in `unsure`. Partial is fine; skip nothing but do not guess.

Template (2 filled rows):
```
[[perk]]
editor_id = "BloodyMess"      # copy from list
form_id = "00094EBA"          # copy from list
plugin = "Fallout3.esm"
kind = "perk"                 # perk | trait | quest | internal (reward/bobblehead/food/other)
ranks = 1
level_req = 6
requires = ""                 # e.g. "Intelligence 5" or "Small Guns 30"
effect = "+5% damage; enemies die in a bloody mess"   # one short mechanics phrase
source = "https://fallout.wikia.com/wiki/Bloody_Mess"
unsure = ""

[[perk]]
editor_id = "PowerArmorTraining"
form_id = "00058FDF"
plugin = "Fallout3.esm"
kind = "quest"
ranks = 1
level_req = 0
requires = ""
effect = "lets the player use power armor without penalty; given by quest"
source = "https://fallout.wikia.com/wiki/Power_Armor_Training"
unsure = "level_req 0 because granted, not chosen"
```
Rule of thumb: names you do not recognise are rewards from quests/DLC/bobbleheads/food: kind = "quest" or "internal", ranks = 1, level_req = 0, unsure = "unknown".

Input list (plugin, form ID in hex, editor ID), 115 records:
```
Fallout3.esm 000770CC YaoGuaiMeatPerk
Fallout3.esm 0006835C PsychoPerk
Fallout3.esm 00061822 WellRestedPerk
Fallout3.esm 00058FDF PowerArmorTraining
Fallout3.esm 000C1A6C MS04PerceptionPerk
Fallout3.esm 000C1A6B MS04StrengthPerk
Fallout3.esm 00099834 GrimReaperSprint
Fallout3.esm 0009982E SizeMatters
Fallout3.esm 0009982D Chemist
Fallout3.esm 00099828 Commando
Fallout3.esm 00099827 ChemResistant
Fallout3.esm 00094EC4 AdamantiumSkeleton
Fallout3.esm 00094EC1 Finesse
Fallout3.esm 00094EBF FastMetabolism
Fallout3.esm 00094EBD NightPerson
Fallout3.esm 00094EBC Cannibal
Fallout3.esm 00094EBB Gunslinger
Fallout3.esm 00094EBA BloodyMess
Fallout3.esm 00094EB9 LadyKiller
Fallout3.esm 00094EB8 BlackWidow
Fallout3.esm 0007B202 ActionGirl
Fallout3.esm 00069310 DaddysGirl
Fallout3.esm 00044CB1 IntenseTraining
Fallout3.esm 00044CB0 Infiltrator
Fallout3.esm 00044CAF ConcentratedFire
Fallout3.esm 00044CAD ImpartialMediation
Fallout3.esm 00044CAC Lawbringer
Fallout3.esm 00044CAB Cyborg
Fallout3.esm 00044CAA ParalyzingPalm
Fallout3.esm 00044CA9 LeadBelly
Fallout3.esm 00044CA8 ContractKiller
Fallout3.esm 00044CA7 NerdRage
Fallout3.esm 00044CA6 Scoundrel
Fallout3.esm 0004494E GunNut
Fallout3.esm 00044948 DaddysBoy
Fallout3.esm 00035E04 MS10Barkskin
Fallout3.esm 000331DF MS03Perk3E
Fallout3.esm 000331DE MS03Perk3D
Fallout3.esm 000331DD MS03Perk3C
Fallout3.esm 000331DC MS03Perk3B
Fallout3.esm 000331DB MS03Perk2E
Fallout3.esm 000331DA MS03Perk2D
Fallout3.esm 000331D9 MS03Perk2C
Fallout3.esm 000331D8 MS03Perk2B
Fallout3.esm 000331D7 MS03Perk1E
Fallout3.esm 000331D6 MS03Perk1D
Fallout3.esm 000331D5 MS03Perk1C
Fallout3.esm 000331D4 MS03Perk1B
Fallout3.esm 00031DE5 Explorer
Fallout3.esm 00031DE3 FortuneFinder
Fallout3.esm 00031DE1 Comprehension
Fallout3.esm 00031DE0 Toughness
Fallout3.esm 00031DDE StrongBack
Fallout3.esm 00031DDB IronFist
Fallout3.esm 00031DD9 Entomologist
Fallout3.esm 00031DD8 Educated
Fallout3.esm 00031DD6 Thief
Fallout3.esm 00031DD3 SwiftLearner
Fallout3.esm 00031DCC Ninja
Fallout3.esm 00031DC5 SolarPowered
Fallout3.esm 00031DC4 ComputerWhiz
Fallout3.esm 00031DC2 RoboticsExpert
Fallout3.esm 00031DBD Tag
Fallout3.esm 00031DBC MysteriousStranger
Fallout3.esm 00031DBB BetterCriticals
Fallout3.esm 00031DBA ActionBoy
Fallout3.esm 00031DB8 MasterTrader
Fallout3.esm 00031DB7 LightStep
Fallout3.esm 00031DB5 AnimalFriend
Fallout3.esm 00031DB4 Sniper
Fallout3.esm 00031DB3 SilentRunning
Fallout3.esm 00031DB2 Pyromaniac
Fallout3.esm 00031DB1 LifeGiver
Fallout3.esm 00031DAD MisterSandman
Fallout3.esm 00031DAC HereandNow
Fallout3.esm 00031DAB DemolitionExpert
Fallout3.esm 00031DAA Scrounger
Fallout3.esm 00031DA9 RadResistance
Fallout3.esm 00030FEB MS03DreamCrusherPerk
Fallout3.esm 0003066B MS03MutationPerk
Fallout3.esm 0002D3A2 MS03Perk1A
Fallout3.esm 0002D3A1 MS03Perk2A
Fallout3.esm 0002D3A0 MS03Perk3A
Fallout3.esm 00024D5C MS08RewardPerk
Fallout3.esm 00003142 ChildAtHeart
Fallout3.esm 00003131 MS09Hematophage
Fallout3.esm 00014B97 LittleLeaguer
Anchorage.esm 0100BF70 DLC02CovertOps
BrokenSteel.esm 01004C71 DLC03QuantumChemist
BrokenSteel.esm 01004C6F DLC03EscalatorToHeaven
BrokenSteel.esm 01004C6E DLC03KarmicRebalance
BrokenSteel.esm 01004C6D DLC03DevilsHighway
BrokenSteel.esm 01004C6C DLC03NuclearAnomaly
BrokenSteel.esm 01004C6B DLC03AlmostPerfect
BrokenSteel.esm 01003213 DLC03DeepSleep
BrokenSteel.esm 01003211 DLC03Puppies
BrokenSteel.esm 010011C2 DLC03NervesOfSteel
BrokenSteel.esm 010011C1 DLC03RadTolerance
BrokenSteel.esm 010011C0 DLC03PartyGirl
BrokenSteel.esm 010011BF DLC03PartyBoy
BrokenSteel.esm 010011BE DLC03Warmonger
BrokenSteel.esm 010011BD DLC03RadAbsorption
BrokenSteel.esm 00031DAC HereandNow
BrokenSteel.esm 0100108E DLC03NoWeakness
PointLookout.esm 01011097 DLC04PungaPoweralt02
PointLookout.esm 01011096 DLC04PungaPoweralt01
PointLookout.esm 0100FC2E DLC04MirelurkEcology
PointLookout.esm 0100D1FE DLC04FF06GhoulEcology
PointLookout.esm 0100D1FD DLC04GrayMatters
PointLookout.esm 0100D1FB DLC04SwingForTheFences
PointLookout.esm 0100D1FA DLC04SuperiorDefender
ThePitt.esm 010073EA DLC01PittFighter
ThePitt.esm 010073E8 DLC01AutoAxpert
ThePitt.esm 01007354 DLC01BoosterShot
Zeta.esm 0100ABB0 DLC05Xenotech
```
