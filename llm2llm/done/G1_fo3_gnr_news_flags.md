# G1 - FO3 Galaxy News Radio: which quest progress changes the broadcast

Goal: name what each GNR news flag means and which quest stage sets it, so our radio interpreter can play the right news; today newvitas/data/fo3/gnr_flags.txt has the effect column almost empty.

Deliver ONE file named `fo3_gnr_news.txt`, one line per row, fields separated by `|`:
`var | set_by_quest_stage | broadcast_effect (max 14 words) | source_url`
Rules: public docs only (UESP, GECK wiki, Fallout wiki, fopdoc, xEdit docs); one source URL per row; no game text (no dialogue/books/notes quotes); never invent IDs, stage numbers or numbers; unknown: leave the meaning empty and write `?: reason` in the source field; partial is fine; no Python. Quest RadioGalaxyNewsQuest 0x00022486, station RadioGalaxyNews 0x00022487, refs 0x00022488 (radius) and 0x00099360 (everywhere, initially disabled), global GNRDishDone 0x0009935F, MQ02 0x00014E88 (stages 20 and 50 run enable/disable). Script vars of RadioGNRScript are listed below; vars named XXClear are floats, each XX is the quest EDID whose completion lets its news story play.

Template (2 rows; the first facts are from the game data, the rest is the format):
```
MQ02Clear | MQ02 200 | ?: needs the exact stage that sets it | https://fallout.fandom.com/wiki/Galaxy_News_Radio
ThreeDogDead | any stage that kills Three Dog | Margaret takes over greetings | https://fallout.fandom.com/wiki/Three_Dog
```
Input (from Fallout3.esm / DLC esm, decoded by us; stage | functions and targets its script runs):
```
RadioGNRScript vars: DashwoodVar,DashwoodEp (radio-play steps); PSAVar,PSANum (PSA set); DadStoryVar; NewsStoryVar; TitleHopeVar,TitleScourgeVar,TitleParadigmVar; ExploitVar,ExploitReady (any quest completed); SongIntro,LastSongPlayed..4,SongsPlayed; LastNews,LastPSA,LastGreeting,LastGreeting2; ThreeDogDead; BadDoesGood (karma < -250 and a good solution); GoodDoesBad (karma > 250 and a bad solution); CG04Done (GameDaysPassed when the player left the vault)
XXClear floats: MQ01 MQ02 MQ03 MQ04 MQ05 MQ06 MQ07 MQ08 MQ09 MS01 MS02 MS03 MS04 MS05 MS06 MS08 MS09 MS10 MS11 MS12 MS14 MS15 MS16 MS17 MS18 (25 flags)
BrokenSteel.esm RadioGNRScript adds floats MQ11Clear DLC03BS1Clear DLC03BS2Clear DLC03BS3Clear (verified).
MQ02 stages (0x14E88): 0,10,20,30,40,50,200[C],250[F]; MS03 stages: 0..250 (see gnr_flags.txt)
```
