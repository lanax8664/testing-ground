# H8 - FO3 unique weapons: base weapon and special effect per EDID

Goal: say for each unique weapon which regular weapon it is a variant of and what makes it special, so the item runner can group them and the UI can show the perk-like effect.

Deliver ONE file named `fo3_unique_weapons.txt`, one row per weapon, fields separated by `|`:
`edid | base_weapon (common name or EDID, empty if none) | special_effect (max 14 words) | source_url`

Rules: public docs only (UESP, Fallout wiki, GECK wiki, xEdit fopdoc); one source URL per row; no game text (no descriptions, no quotes); never invent IDs or numbers; use only the EDIDs below; unknown: leave the field empty and write `?: reason` in the source field; partial is fine; empty file with a reason is allowed. Mark DLC items (plugin column) as given. Effects that exist only as stats (higher damage, bigger clip) can be written "stat variant: <what differs>".

Real data (decoded by us, 52 `WeapUnique*` weapons over Fallout3.esm and the 5 add-ons): FormID EDID plugin | base damage, clip, health, animation type, base V.A.T.S. to-hit, critical damage, enchantment (EITM) form or `-`:
```
0x00066346 WeapUniqueSydneys10mmSubGunFollwerVersion Fallout3 | dmg 9 clip 50 hp 250 Pistol - Ballistic (1 Hand) vats 8 crit 9 ench -
0x000CB602 WeapUniqueKnifeCombat Fallout3 | dmg 10 clip 12 hp 600 Melee (1 Hand) vats 12 crit 13 ench -
0x000CB601 WeapUniquePowerFist Fallout3 | dmg 25 clip 12 hp 600 Hand to Hand vats 12 crit 25 ench -
0x000CB548 WeapUniqueVictoryRifle Fallout3 | dmg 40 clip 5 hp 300 Rifle - Automatic (2 Hand) vats 16 crit 40 ench -
0x000CB547 WeapUniqueVengeance Fallout3 | dmg 11 clip 240 hp 2000 Handle (2 Hand) vats 45 crit 12 ench -
0x000CB546 WeapUniqueBreaker Fallout3 | dmg 12 clip 12 hp 150 Melee (2 Hand) vats 40 crit 0 ench -
0x000CAFA9 WeapUniqueJundersBrassKnuckles Fallout3 | dmg 12 clip 12 hp 200 Hand to Hand vats 5 crit 12 ench -
0x000C80BE WeapUniqueStabhappy Fallout3 | dmg 10 clip 12 hp 600 Melee (1 Hand) vats 12 crit 15 ench -
0x000C80BD WeapUniqueBurnmaster Fallout3 | dmg 24 clip 60 hp 200 Handle (2 Hand) vats 45 crit 1 ench 0x00044B30
0x000C80BC WeapUniqueExcalibat Fallout3 | dmg 13 clip 12 hp 600 Melee (2 Hand) vats 30 crit 13 ench -
0x000C80BB WeapUniqueCursebreaker Fallout3 | dmg 13 clip 12 hp 600 Melee (2 Hand) vats 30 crit 13 ench -
0x000C80BA WeapUniqueFirelance Fallout3 | dmg 80 clip 10 hp 200 Pistol - Energy (1 Hand) vats 15 crit 80 ench 0x00044B30
0x000C80B9 WeapUniqueLoveTap Fallout3 | dmg 8 clip 12 hp 100 Hand to Hand vats 5 crit 8 ench -
0x000C80B8 WeapUniqueCloversCleaver Fallout3 | dmg 15 clip 1 hp 500 Melee (1 Hand) vats 27 crit 27 ench -
0x000C800E WeapUniqueXuanlongAssaultRifle Fallout3 | dmg 12 clip 36 hp 400 Rifle - Automatic (2 Hand) vats 45 crit 12 ench -
0x000C6E5B WeapUniqueJackTheRipper Fallout3 | dmg 30 clip 12 hp 800 Melee (1 Hand) vats 27 crit 15 ench -
0x000C553F WeapUniqueProtectronGaze Fallout3 | dmg 24 clip 20 hp 500 Pistol - Energy (1 Hand) vats 18 crit 24 ench -
0x000C553E WeapUniqueAntSting Fallout3 | dmg 4 clip 12 hp 250 Melee (1 Hand) vats 10 crit 4 ench 0x000CC83D
0x000C310F WeapUniqueBoardOfEducation Fallout3 | dmg 12 clip 12 hp 150 Melee (2 Hand) vats 40 crit 12 ench -
0x000BFF62 WeapUniqueShocker Fallout3 | dmg 20 clip 12 hp 400 Hand to Hand vats 12 crit 20 ench 0x000BFF63
0x00066C77 WeapUniqueTheBreak Fallout3 | dmg 6 clip 1 hp 200 Melee (2 Hand) vats 12 crit 6 ench -
0x00066C76 WeapUniqueOlPainless Fallout3 | dmg 30 clip 5 hp 500 Rifle - Ballistic (2 Hand) vats 42 crit 30 ench -
0x000B2644 WeapUniqueMissLauncher Fallout3 | dmg 20 clip 1 hp 100 Launcher (2 Hand) vats 45 crit 0 ench -
0x000A874B WeapUniqueTenderizer Fallout3 | dmg 30 clip 12 hp 750 Melee (2 Hand) vats 45 crit 15 ench -
0x00060C2C WeapUniqueZhuRongChinesePistol Fallout3 | dmg 4 clip 10 hp 200 Pistol - Ballistic (1 Hand) vats 18 crit 4 ench 0x00044B30
0x00092966 WeapUniqueReservistsRifle Fallout3 | dmg 40 clip 3 hp 150 Rifle - Automatic (2 Hand) vats 16 crit 40 ench -
0x00078442 WeapUniqueHighwaymansFriendTireIron Fallout3 | dmg 10 clip 12 hp 500 Melee (1 Hand) vats 4 crit 10 ench -
0x00078441 WeapUniqueVancesChineseSword Fallout3 | dmg 15 clip 1 hp 750 Melee (1 Hand) vats 27 crit 20 ench -
0x00078440 WeapUniqueButchToothpick Fallout3 | dmg 10 clip 1 hp 150 Melee (1 Hand) vats 1 crit 13 ench -
0x0007843F WeapUniqueFawkesSuperSledge Fallout3 | dmg 32 clip 1 hp 1000 Melee (2 Hand) vats 45 crit 32 ench -
0x0007843D WeapUniqueOGradysPoliceBaton Fallout3 | dmg 6 clip 1 hp 400 Melee (1 Hand) vats 21 crit 6 ench -
0x0006B53A WeapUniqueKneecapper Fallout3 | dmg 75 clip 2 hp 250 Pistol - Ballistic (1 Hand) vats 25 crit 0 ench -
0x0006B539 WeapUniqueA321PlasmaRifle Fallout3 | dmg 50 clip 12 hp 1200 Rifle - Automatic (2 Hand) vats 17 crit 50 ench -
0x0006B538 WeapUniqueMS18Minigun Fallout3 | dmg 7 clip 240 hp 1500 Handle (2 Hand) vats 45 crit 0 ench -
0x0006B536 WeapUniqueSmugglersEndLaserPistol Fallout3 | dmg 18 clip 30 hp 500 Pistol - Energy (1 Hand) vats 18 crit 18 ench -
0x0006B535 WeapUniqueBlackBartsBBGun Fallout3 | dmg 8 clip 100 hp 100 Rifle - Ballistic (2 Hand) vats 30 crit 8 ench -
0x0006B534 WeapUniqueTerribleShotgun Fallout3 | dmg 80 clip 12 hp 350 Rifle - Ballistic (2 Hand) vats 35 crit 40 ench -
0x0006B533 WeapUniqueWandaAssaultRifle Fallout3 | dmg 12 clip 30 hp 450 Rifle - Automatic (2 Hand) vats 45 crit 12 ench -
0x0006B532 WeapUniqueLawDog32CalPistol Fallout3 | dmg 9 clip 5 hp 150 Pistol - Ballistic (1 Hand) vats 15 crit 9 ench -
0x0006B531 WeapUniqueColAutumns10mmPistol Fallout3 | dmg 13 clip 12 hp 225 Pistol - Ballistic (1 Hand) vats 15 crit 13 ench -
0x0006E7CC WeapUniqueSydneys10mmSubGun Fallout3 | dmg 9 clip 50 hp 250 Pistol - Ballistic (1 Hand) vats 8 crit 9 ench -
0x00061793 WeapUniqueWazerWifle Fallout3 | dmg 28 clip 30 hp 1800 Rifle - Energy (2 Hand) vats 16 crit 28 ench -
0x000303A2 WeapUniqueBlackhawk Fallout3 | dmg 55 clip 6 hp 360 Pistol - Ballistic (1 Hand) vats 18 crit 45 ench -
0x0003422B WeapUniqueMIRV Fallout3 | dmg 10 clip 8 hp 300 Launcher (2 Hand) vats 30 crit 0 ench -
0x0100A7CB DLC01WeapUniqueBill32CalPistol ThePitt | dmg 10 clip 5 hp 250 Pistol - Ballistic (1 Hand) vats 15 crit 15 ench -
0x0006B538 WeapUniqueMS18Minigun BrokenSteel | dmg 7 clip 240 hp 1500 Handle (2 Hand) vats 45 crit 0 ench -
0x0100B806 DLC03WeapUniqueCallahansMagnum BrokenSteel | dmg 65 clip 6 hp 400 Pistol - Ballistic (1 Hand) vats 18 crit 50 ench -
0x0100ED14 DLC04WeapUniqueRewardRifle PointLookout | dmg 45 clip 10 hp 700 Rifle - Ballistic (2 Hand) vats 20 crit 45 ench -
0x0100ED0F DLC04WeapUniqueDismemberer PointLookout | dmg 25 clip 12 hp 600 Melee (2 Hand) vats 30 crit 40 ench 0x0100ED12
0x0100D5B3 DLC04WeapUniquePasFishingAid PointLookout | dmg 80 clip 2 hp 300 Rifle - Ballistic (2 Hand) vats 30 crit 40 ench -
0x0100D5A8 DLC04WeapUniqueFertilizerShovel PointLookout | dmg 15 clip 12 hp 400 Melee (2 Hand) vats 30 crit 30 ench 0x0100D5A7
0x0100AB86 DLC05WeapUniquePlasmaPistol Zeta | dmg 80 clip 16 hp 600 Pistol - Energy (1 Hand) vats 21 crit 75 ench -
```
Template (2 rows; `WeapUniqueVengeance` stats are real: 11 damage, clip 240, laser gatling type "Handle (2 Hand)"):
```
WeapUniqueVengeance | Gatling Laser | (helper fills) | (helper fills)
WeapUniqueExcalibat | Baseball Bat | (helper fills) | (helper fills)
```
