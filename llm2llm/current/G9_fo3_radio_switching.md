# G9 - FO3 Pip-Boy radio: when each station is enabled and how Enclave Radio switches

Goal: for each Pip-Boy station below say when its placed reference is enabled or disabled (quest stage, event, cell) and what its range means, so the radio interpreter turns stations on in the right order; stations list and music rotation are already in newvitas/data/fo3/radio.toml, do not repeat them.

Deliver ONE file named `fo3_radio_switch.txt`, one line per row, fields separated by `|`:
`station_edid | enabled_when (max 12 words) | disabled_when (max 12 words) | notes (max 12 words) | source_url`
Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc, xEdit docs); one source URL per row; no game text (no dialogue/books/notes quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; no Python. Row data: station form, flags (0x20000 = radio station, 0x40000000 = continuous), refs as ref@cell:range type[:initially disabled], and the quest names the station uses. RadioEnclaveScript (Enclave Radio) vars: LastQuote,LastQuote2,LastQuote3,LastSpeech,LastSpeech2,LastSpeech3,LastAddress,LastSpeechIntro,LastSong,LastSong2,LastSong3,SpeechStep. Enclave Radio: quest RadioEnclaveQuest 0x00019A1A has no stages; the ref in cell RavenRock04 starts disabled with range Everywhere; MQ05 and MQ09 are the quests the public docs tie to its speeches.

Template (2 rows; the first facts are from the game data, the rest is the format):
```
RadioEnclave | ?: not confirmed which quest stage enables ref 0x0002248E | Raven Rock destroyed (Broken Steel) | ref starts disabled, range Everywhere | https://fallout.fandom.com/wiki/Enclave_Radio
FFRadioSignal01 | when its radio cache is looted or found (ref in FFRadioCache01, starts disabled) | ?: reason | radius range | https://fallout.fandom.com/wiki/Fallout_3_radio_signals
```
Input (from Fallout3.esm / DLC esm, decoded by us; stage | functions and targets its script runs):
```
0x00018774 RadioEnclave flags=0x40020000 pipboy=true refs=0x0002248E@RavenRock04:Everywhere:disabled quest=RadioEnclaveQuest
0x0001FE3F FFRadioSignal03 flags=0x40020000 pipboy=true refs=0x0001FD0C@FFRadioCache03:Radius:disabled quest=FFRadioSignals03
0x00022487 RadioGalaxyNews flags=0x40020000 pipboy=true refs=0x00022488@?:Radius,0x00099360@?:Everywhere:disabled quest=RadioGalaxyNewsQuest
0x00023963 FFRadioSignal04 flags=0x40020000 pipboy=true refs=0x0002362A@FFRadioCache04:Radius:disabled quest=FFRadioSignals04
0x0002485B MS16Radio101 flags=0x40020000 pipboy=true refs= quest=
0x0002A3F5 FFRadioSignal05 flags=0x40020000 pipboy=true refs=0x0002A34E@FFRadioCache05:Radius:disabled quest=FFRadioSignals05
0x0002DF15 FFRadioSignal07 flags=0x40020000 pipboy=true refs=0x0002DCB6@FFRadioCache07:Radius:disabled quest=FFRadioSignals07
0x0003926E FFRadioSignal06 flags=0x40020000 pipboy=true refs=0x00039220@FFRadioCache06:Radius:disabled quest=FFRadioSignals06
0x0003D758 FFRadioSignal08 flags=0x40020000 pipboy=true refs=0x0003D75B@FFRadioCache08:Radius:disabled quest=FFRadioSignals08
0x0003E930 FFRadioSignal09 flags=0x40020000 pipboy=true refs=0x0003E920@FFRadioCache09:Radius:disabled quest=FFRadioSignals09
0x00048136 FFEU07RadioBeacon flags=0x00020000 pipboy=true refs=0x00048138@?:Radius quest=
0x00066FE5 RadioEnclavePASystem flags=0x00020200 pipboy=true refs= quest=
0x0006F6A5 FFRadioSignal01 flags=0x40020000 pipboy=true refs=0x0007E4B4@FFRadioCache01:Radius:disabled quest=FFRadioSignals01
0x0007161E RadioVault101 flags=0x40020200 pipboy=true refs=0x0007161F@Vault101d:LinkedInteriors:disabled,0x000B59CD@Vault101dMS16:LinkedInteriors quest=RadioVault101PA
0x0007C707 AlienRadioBeacon flags=0x00020000 pipboy=true refs=0x0007C709@?:Radius quest=
0x0007C708 MamaDolceRadioBeacon flags=0x40020000 pipboy=true refs=0x0007C70A@?:Radius quest=
0x00083511 MS16Vault101ExternalRadio flags=0x40020000 pipboy=true refs=0x00083512@?:Radius:disabled quest=MS16,MS16RadioVault101External
0x0008A3BB MS18RadioSignal flags=0x40020000 pipboy=true refs=0x0008A3BC@?:Radius quest=MS18Radio
0x0008A6DA MS17AgathasRadio flags=0x40020000 pipboy=true refs=0x0008A6DB@AgathasHouseInterior:Everywhere:disabled quest=MS17Radio
0x00093BA9 FFRadioSignal02 flags=0x40020000 pipboy=true refs=0x00093BAB@FFRadioCache02:Radius:disabled quest=FFradioSignals02
```
