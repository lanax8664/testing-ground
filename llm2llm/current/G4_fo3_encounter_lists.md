# G4 - FO3 wasteland encounter lists and zones: contents and meaning

Goal: for each encounter zone (ECZN) and creature list (LVLC) below, say what it is for (creature group, region or scripted use) and how zone level and respawn work, so encounters.toml (2 of 18 verified) can be rebuilt from the real records.

Deliver ONE file named `fo3_encounters.txt`, one line per row, fields separated by `|`:
`kind(ECZN/LVLC) | edid | purpose (max 14 words) | region_or_users (max 8 words) | source_url`
Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc, xEdit docs); one source URL per row; no game text (no dialogue/books/notes quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; no Python. ECZN rows: formid edid min=minimum level flags (1 = Never Resets). LVLC rows: formid edid then entries as levelxcount reference. Cell placement (XEZN) is not embedded: give region only if a public page names it, else empty with ?:. Rows may be grouped (e.g. all *Respawn zones) by writing edid as a prefix with a trailing *.

Template (2 rows; the first facts are from the game data, the rest is the format):
```
ECZN | DefaultRaider | default zone used by raider spawns, level 3 minimum, never resets | generic raider placements | https://tes5edit.github.io/fopdoc/Fallout3/Records/ECZN.html
LVLC | EncWastelandDog | random wasteland dog encounter list | wasteland random encounters | https://fallout.fandom.com/wiki/Fallout_3_random_encounters
```
Input (from Fallout3.esm / DLC esm, decoded by us; stage | functions and targets its script runs):
```
0x00070ED8 EncWastelandWeak: 1x1 0x0001CFA3; 1x1 0x0009189C; 1x1 0x0001CF9F
0x00070ED9 EncWastelandTough: 1x1 0x0001CF9A; 1x1 0x000A5C74
0x000C48EF EncWastelandMoleRat: 1x1 0x0001CF9F; 5x1 0x00071897; 5x1 0x0001CF9D; 9x1 0x0001CFA0; 12x1 0x0001CF9E; 16x1 0x00070ED9
0x000C48EE EncWastelandBloatfly: 1x1 0x0009189C; 5x1 0x00071897; 5x1 0x0001CF9D; 9x1 0x0001CFA0; 12x1 0x0001CF9E; 16x1 0x00070ED9
0x000C48ED EncWastelandDog: 1x1 0x0001CFA3; 5x1 0x00071897; 5x1 0x0001CF9D; 9x1 0x0001CFA0; 12x1 0x0001CF9E; 16x1 0x00070ED9
0x0002359E EncWasteland: 1x1 0x00070ED8; 5x1 0x00071897; 5x1 0x0001CF9D; 9x1 0x0001CFA0; 12x1 0x0001CF9E; 16x1 0x00070ED9
0x000A86EC EncSuperMutantGunOrMelee: 1x1 0x0002359F; 1x1 0x0003A14A
0x00071897 EncRobotArmyWasteland: 1x1 0x000A592B; 7x1 0x000A5C6C; 11x1 0x00021EBD
0x00070ECF EncRobotTalon: 1x1 0x0001CF8F; 7x1 0x0001CF89; 11x1 0x00021EBD; 16x1 0x0005F9CF
0x000A86EA FFSuperMutantRandom: 1x1 0x0002359F; 1x1 0x0003A14A; 1x1 0x00092C53; 1x1 0x00092C50; 1x1 0x0002359F; 1x1 0x0003A14A; 1x1 0x0003A14A; 1x1 0x0002359F

0x0007E700 RepDaveZone min=3 flags=1
0x0007D7A5 EnclaveNoRespawn min=5 flags=1
0x0007D7A4 RaiderRespawn min=3 flags=0
0x0007D785 RaiderNoRespawn min=3 flags=1
0x0007D3F5 EvergreenMillsZoneRespawn min=3 flags=0
0x0007D2C2 HitSquadZone min=20 flags=3
0x00076307 ProjectPurityExteriorMutantsZone min=0 flags=1
0x00072781 DCLenfantPlazaRespawn min=7 flags=1
0x00072780 DCGeorgetownRespawn min=7 flags=0
0x00071F65 DCDupontCircleRespawn min=3 flags=0
0x00071F64 DCVernonSquareRespawn min=7 flags=0
0x00071989 RivetCityForeZone min=5 flags=0
0x00070C75 DCLangleyOaksRespawn min=7 flags=0
0x00070BCD DCSewardParkRespawn min=7 flags=1
0x00070BCC FortConstantineZone min=5 flags=1
0x00070BCA FortBannisterZone min=5 flags=1
0x00070AC2 DCFallsChurchRespawn min=7 flags=0
0x00070AC1 DCPennsylvaniaAveRespawn min=7 flags=0
0x00070ABF DCTakomaParkRespawn min=7 flags=0
0x0006AB7D TempleOftheUnionZone min=0 flags=0
0x00064BF8 DCTheMallRespawn min=7 flags=0
0x00057513 WastelandZone min=100 flags=2
0x000C0CBF RCGuardZone min=3 flags=0
0x000A53F6 FollowerEncounterZone min=2 flags=0
0x0003E5EB Shalebridge02 min=7 flags=0
0x000A86FD DefaultEnclave min=3 flags=1
0x000A86FB DefaultMirelurk min=8 flags=1
0x000A86F7 DefaultRaider min=3 flags=1
0x000A86F5 DefaultTalonCompany min=7 flags=1
0x000A86F3 DefaultFeralGhoul min=5 flags=1
0x000A86F1 DefaultRobot min=7 flags=1
0x000A86EF DefaultSupermutant min=6 flags=1
0x000A86ED DefaultAnt min=7 flags=1
0x00056FFA FortIndependence min=5 flags=1
0x00035AC8 DCAlexandria min=7 flags=1
0x00035AC7 DCMonticelloPark min=7 flags=1
0x00035AC6 DCAnnandale min=7 flags=1
0x00035AC5 DCHolmesRun min=5 flags=1
0x00035AC4 DCJeffersonDistrict min=7 flags=1
0x00035AC3 DCSevenCorners min=3 flags=1
0x00035AC2 DCCrystalCity min=3 flags=1
0x00035AC1 DCArlingtonCemetary min=1 flags=1
0x00035AC0 DCFallsChurch min=7 flags=1
0x00035ABE DCLangleyOaks min=7 flags=1
0x00035ABD DCBuzzardPoint min=5 flags=1
0x00035ABC DCSouthwestWaterfront min=5 flags=1
0x00035ABB DCSewardPark min=7 flags=1
0x00035ABA DCGeorgetown min=7 flags=1
0x00035AB9 DCLenfantPlaza min=7 flags=0
0x00035AB8 DCTheMall min=7 flags=1
0x00035AB7 DCPennsylvaniaAve min=7 flags=1
0x00035AB6 DCFreedomStreet min=7 flags=1
0x00035AB5 DCVernonSquare min=7 flags=1
0x00035AB4 DCTakomaPark min=7 flags=1
0x00035AB3 DCRockCreekEstates min=7 flags=1
0x00035AB2 DCDupontCircle min=3 flags=1
0x00035AB1 DCAdamsMorgan min=7 flags=1
0x00035AB0 DCChevyChase min=6 flags=1
0x00035AAF BigTownZone min=6 flags=0
0x00035AAE LittleLamplightZone min=4 flags=1
0x00035AAD UnderworldZone min=5 flags=0
0x00035AAC OasisZone min=8 flags=1
0x00035AAB RivetCityZone min=5 flags=0
0x00035AAA MegatonZone min=1 flags=0
0x00035AA9 ParadiseFallsZone min=5 flags=1
0x00035AA8 CitadelZone min=5 flags=0
0x00035AA7 TaftTunnel min=5 flags=1
0x00035AA6 yInfestedSewer min=1 flags=1
0x00035AA5 yFreedomStreetSewers min=1 flags=1
0x00035AA3 CliffsideCave min=3 flags=1
0x00035AA2 YaoGuaiDen min=9 flags=1
0x00035AA1 WheatonArmory min=5 flags=1
0x00035AA0 WashingtonMonument min=1 flags=0
0x00035A9F WarringtonMetro min=5 flags=1
0x00035A9E VaultTecHQ min=7 flags=1
0x00035A9D Vault92Zone min=9 flags=1
0x00035A9C Vault87 min=6 flags=1
0x00035A9B Vault112 min=9 flags=1
0x00035A9A Vault108 min=5 flags=1
0x00035A99 Vault106 min=5 flags=1
0x00035A98 Vault101Zone min=1 flags=0
0x00035A97 TepidSewer min=3 flags=1
0x00035A96 TenpennyTowerZone min=5 flags=1
0x00035A95 SuperDuperMartZone min=3 flags=1
0x00035A94 SpringvaleSchool min=2 flags=1
0x00035A93 Shalebridge01 min=7 flags=0
0x00035A92 RooseveltHS min=6 flags=1
0x00035A91 RockCreekCave min=8 flags=1
0x00035A90 RobcoFactory min=7 flags=1
0x00035A8F RedRacer min=5 flags=1
0x00035A8E RavenRock min=5 flags=1
0x00035A8D ProjectPurity min=6 flags=1
0x00035A8C OurLadyHope min=6 flags=1
0x00035A8B NukaColaPlant min=8 flags=1
0x00035A8A NtlGuardDepot min=7 flags=1
0x00035A89 EvergreenMillsZone min=3 flags=1
0x00035A88 NationalArchives min=6 flags=1
0x00035A87 MuseumTech min=6 flags=1
0x00035A86 MuseumAmerican min=5 flags=1
0x00035A85 MetroCenter min=5 flags=1
0x00035A84 MerestiMetro min=5 flags=1
0x00035A83 MirelurkNestingHole min=8 flags=1
0x00035A82 AnchorageMemorial min=8 flags=1
0x00035A81 MariposaStation min=7 flags=1
0x00035A80 MamaDolce min=5 flags=1
0x00035A7F LOBEnterprises min=7 flags=1
0x00035A7E LincolnMemorialZone min=5 flags=1
0x00035A7D HasmatDisposalZone min=5 flags=1
0x00035A7C LairAntAgonizerZone min=7 flags=1
0x00035A7B JuryMetro min=3 flags=1
0x00035A7A IrradiatedSewer min=5 flags=1
0x00035A79 HubrisComics min=5 flags=1
0x00035A78 HamiltonsHideaway min=11 flags=1
0x00035A77 GermPoliceHQZone min=6 flags=1
0x00035A76 FriendshipMetro min=5 flags=1
0x00035A75 ForgeZone min=7 flags=1
0x00035A74 FloodedSewer min=8 flags=1
0x00035A73 StatesmanHotel min=6 flags=1
0x00035A72 EasternMarket min=3 flags=1
0x00035A71 DunwichBuilding min=5 flags=1
0x00035A70 DeathclawSanctuary min=14 flags=1
0x00035A6F CorvegaFactory min=7 flags=1
0x00035A6E ArlingtonLibrary min=5 flags=1
0x00035A6D zcConnectivity min=5 flags=3
0x00035A6C AlexandriaArms min=3 flags=1
0x00035A6B ChryslusBuilding min=6 flags=1
0x00035A6A CapitolBuilding min=7 flags=1
0x00035A69 FranklinMetro min=5 flags=1
0x00035A68 AbandonedSewer min=8 flags=1
```
