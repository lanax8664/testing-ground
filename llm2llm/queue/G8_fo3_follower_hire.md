# G8 - FO3 follower hire/fire mechanism (quest variables and script calls)

Goal: describe, per companion, which hire/fire variables and calls the follower scripts use and when each changes, so one generic follower module can drive all of them; recruitment karma bands are already in newvitas/data/fo3/companions.toml, do not repeat them.

Deliver ONE file named `fo3_followers.txt`, one line per row, fields separated by `|`:
`companion | var_or_quest | meaning (max 12 words) | when_it_changes (max 12 words) | source_url`
Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc, xEdit docs); one source URL per row; no game text (no dialogue/books/notes quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; no Python. Hire quests (no stages, script-driven): FollowersHireDogmeat 0x000943ED, FollowersHireCharon 0x000371D2, FollowersHireClover 0x000943EC, FollowersHireButch 0x0009426D, FollowersHireFawkes 0x000943EE, FollowersHireJericho 0x0002FA33, FollowersHireCross 0x00062736, FollowersHireRL3 (script FollowersHireRL3SCRIPT 0x00054E27); manager quest Followers 0x000371D1 with script FollowersQuestSCRIPT 0x00037138. Also FollowersCharonContractSCRIPT 0x00037139, FollowersJerichoQuestSCRIPT 0x0002FA34.

Template (2 rows; the first facts are from the game data, the rest is the format):
```
Charon | CharonHired | (helper fills: meaning) | (helper fills: when) | https://fallout.fandom.com/wiki/Charon
Dogmeat | DogmeatWaitingLeaveDay | (helper fills) | (helper fills) | https://fallout.fandom.com/wiki/Dogmeat
```
Input (from Fallout3.esm / DLC esm, decoded by us; stage | functions and targets its script runs):
```
FollowersQuestSCRIPT vars: PlayerHasFollower, FollowerWaitingLeaveDay(float), DogmeatWaitingLeaveDay(float), PlayerOwnsContract, CharonHired/Fired, FawkesHired/Fired, JerichoConvince/Hired/Fired, CrossDismissedPlayer, StarPaladinCrossHasBeenHired/Hired/Fired, ButchHired/Fired, RL3Hired/Fired, CloverHired/Fired, DogmeatHired/Fired
Calls used (count): GetInCell(16) ShowMessage(8) SetPlayerTeammate(8) RemoveFromFaction(8) MoveTo(8) GetInSameCell(8) SetCombatStyle(7) IsFollowingShort/Long/Default(7 each) SetFactionRank(2)
MS12Fin stage 1 and 2 moveto every follower ref (Butch Charon Clover DogMeat Jericho Fawkes Sydney RL3 Red Shorty StarPaladinCross Sticky VictoriaWatts) to one marker
```
