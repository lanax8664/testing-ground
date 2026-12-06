# Request A1 — F11 redo: fill worldspace FormIDs and add the missing add-on worlds (one TOML file)

## Project (context only)
Code: https://github.com/lanax8664/testing-ground/tree/fo3-vita — `newvitas/` Vita app + cooker. We port Fallout 3 GOTY (load order Fallout3.esm, Anchorage.esm, ThePitt.esm, BrokenSteel.esm, PointLookout.esm, Zeta.esm) to the Vita.
Previous answer (F11, adopted as newvitas/data/fo3/worlds.toml): https://github.com/lanax8664/testing-ground/blob/fo3-vita/newvitas/data/fo3/worlds.toml
Its format (`[[world]]` plugin/edid/object_id/parent/own_map/kind/reached_from/source, then `[[addon]]`) stays unchanged.

## Problem
F11 had 13 of 29 worlds with an empty object_id, and it omitted real cooked add-on worlds. Ground truth is the cooked list below (`W<formid> <edid> ...`, the FormID's top byte is the load-order index: 00 Fallout3, 01 Anchorage, 02 ThePitt, ...). The 16 IDs F11 gave all matched this list.

## Task
Output the complete corrected worlds.toml:
1. Set object_id (low 6 hex digits) and keep plugin consistent with the load-order byte for EVERY world listed in the ground truth below.
2. Add the cooked worlds F11 missed: DLC01PittWorld, DLC01MarketSquare, DLC01tFredWorld, DLC01Haven, DLC01Raidertime, DLC01FXWorldSpace, DLC03AdamsAFB, DLC03RelayStation, DLC03CitadelWorld, DLC4Bog, Oasis, OasisHarold, MamaDolcesWorld, WashMonTop (note: F11 may have used other edids for the same worlds — dedupe by FormID; keep the ground-truth edid).
3. Fill parent / own_map / kind / reached_from with your best knowledge of the game; mark anything unsure with `# UNSURE: reason`. Do not invent FormIDs: for worlds not in the ground truth leave empty.
4. Worlds absent from the ground truth (e.g. Interiors, CitadelWorld, TranquilityLane, GNRroofWorld, TLandscape) must stay only if they are real WRLD records; otherwise drop them.

## Ground truth (cooked/worlds.txt)
```
W0000003C Wasteland 1,0,0,0,4096 R0000003C Wasteland
W01000804 DLC02BaileysCrossroads 0.75,-22000,-35000,26624,-24576 R0000003C Bailey's Crossroads
W01000BF2 DLC02Glacier 1.5,95000,-50000,0,10240 R01000E28 Anchorage Cliffs
W01000E27 DLC02Overlook 1,50000,-20000,-4096,-2048 R01000E28 Artillery Overlook
W01000E28 DLC02AnchorageBattle 1.125,-5000,-35000,8192,30720 R01000E28 Anchorage
W0100161B DLC02ChineseHQ 1,-5000,-35000,30720,18432 R01000E28 Chinese HQ
W010020D7 tLandscapeDUPLICATE000 1,0,0,6144,10240 R010020D7 TestLandscape
W020008C0 DLC01PittWorld 2,1000,5000,4096,26624 R020008C0 The Pitt
W02000D91 DLC01MarketSquare 2,18000,17500,4096,10240 R020008C0 Downtown
W02000F0C DLC01tFredWorld 1,0,0,0,2048 R02000F0C FredTestWorld
W020011A9 DLC01SteelMillExterior 1.6,-6000,20500,-4096,-12288 R020008C0 The Steelyard
W020011AA DLC01Haven 2,14000,34500,0,4096 R020008C0 Uptown
W0200A395 DLC01Raidertime 1,0,0,2048,2048 R0200A395 test01raiders
W0200B480 DLC01FXWorldSpace 1,0,0,0,2048 R0200B480 Worldsapce for FX region data
W03000803 DLC03AdamsAFB 0.95,0,0,-8192,0 R03000803 Adams Air Force Base
W03000B0D DLC03RelayStation 1.45,800,600,2048,0 R03000B0D Satellite Relay Station
W03001B65 DLC03CitadelWorld 1,0,0,38912,-53248 R03001B65 The Citadel Courtyard
W04000802 DLC4Pointlookout 0.91,-3800,2200,22528,16384 R04000802 Point Lookout
W0400A88C DLC4Bog 5.22,-44400,17800,12288,10240 R0400A88C Sacred Bog
W00000A74 MegatonWorld 1,0,0,0,-14336 R0000003C Megaton
W0002F222 ParadiseFalls 1,0,0,-28672,77824 R0000003C Paradise Falls
W000A0C2B Oasis 1,0,0,-6144,61440 R0000003C Oasis
W0001A260 DCworld15 0.3,2132,-22000,30720,-36864 R0000003C Mason District
W0001A25D DCworld18 0.35,-4000,10000,34816,-45056 R0000003C Arlington National Cemetery
W0001A265 DCworld10 0.5,1500,-5000,45056,-32768 R0000003C L'Enfant Plaza
W0001A263 DCworld11 1,0,0,53248,-26624 R0000003C Georgetown
W00018DE6 DCworld01 0.5,2048,6076,55296,-20480 R0000003C Chevy Chase
W0001A264 DCworld12 0.4,-25200,5000,104448,-49152 R0000003C Seward Square
W0001A25E DCworld17 0.5,0,2000,26624,-53248 R0000003C Falls Church
W0004D49B OasisHarold 1,0,0,-4096,114688 R0000003C The Grove
W0001A266 DCworld09 0.4,-2850,-2248,61440,-34816 R0000003C The Mall
W0004C4D1 MamaDolcesWorld 0.5,-5000,17000,22528,-65536 R0000003C Mama Dolce's Loading Yard
W0001A267 DCworld08 0.5,-800,-1000,55296,-26624 R0000003C Pennsylvania Avenue
W0001A26C DCworld03 0.5,-2048,-1500,38912,-16384 R0000003C Dupont Circle
W0001A269 DCworld06 0.75,-8000,1000,65536,-18432 R0000003C Vernon Square
W000C617E WashMonTop 0.4,850,-2248,57344,-34816 R0000003C The Washington Monument
W0001A26A DCworld05 0.4,-6096,-6758,88064,-12288 R0000003C Takoma Park
W00029AAA StatesmanRoofWorld 1,-11000,2000,79872,-26624 R0000003C Statesman Hotel Roof
```

## Rules
Output only the .toml file. No game text. Must parse with a standard TOML 1.0 parser.
