# G10 - FO3 karma hit squads (Regulators / Talon Company): trigger rules as Rust

Goal: turn the two original hit-squad control scripts below into Rust so our world runner enables Regulators for evil karma and Talon Company for good karma exactly like the original.

Deliver ONE file named `fo3_hit_squads.rs` (Rust 2021, std only, no crates, no Python), checked with `rustc --edition 2021 --test fo3_hit_squads.rs`; exact signatures below; a doc comment per function naming the source (UESP "Fallout 3:Regulators", "Fallout 3:Talon Company", GECK wiki); 3 `#[test]`s. Undecidable part: most normal choice marked `// CHOICE: <why>`. No game text.

Real data (Fallout3.esm): GLOBs KarmaEvil=-250 (0x00041E80), KarmaVeryEvil=-750, KarmaGood=250 (0x00041E81), KarmaVeryGood=750. FACTs RegulatorFaction 0x0003E53F, TalonCompany 0x0004443B, FFHitSquadFaction 0x0003E544. Quest FFHitSquadQuest 0x0003E570 (no stages; script vars TalonGreeted, RegulatorGreeted). LVLNs EncRegulatorGun 0x0007E953 (VarRegulator1Gun 0x0007E954, 2Gun 0x0007E955, 3Gun 0x0007E956), EncTalonGun 0x0004449A, EncTalonMelee 0x0004449B, EncTalonSniper 0x0007F503, EncTalonRandom 0x000444AF, EncTalonSpecial 0x000444AE. Quest GenericTalonCompany 0x0004ADEF. Perk EDIDs in the scripts: Lawbringer, ContractKiller. RegulatorSCRIPT OnLoad removes leather/combat/metal/Talon armor and equips a duster; TalonHitSquadSCRIPT adds a note once.

```rust
pub struct Squad { pub done_once: bool }   // the scripts' DoOnce
/// Player.GetAV Karma, Player.GetLevel, HasPerk Lawbringer, GetDistance Player in game units.
pub fn regulators_should_spawn(s: &mut Squad, karma: i32, level: u32, has_lawbringer: bool, dist: f32) -> bool
pub fn talon_should_spawn(s: &mut Squad, karma: i32, level: u32, has_contract_killer: bool, dist: f32) -> bool
/// Some("RegulatorFaction") for karma <= KarmaEvil, Some("TalonCompany") for karma >= KarmaGood, else None.
pub fn squad_for_karma(karma: i32) -> Option<&'static str>
```
Tests, template (write the 3rd, karma 0 spawns neither, and hand-compute it in a comment):
```rust
#[test] fn evil_spawns_regulators_once() { let mut s = Squad { done_once: false }; assert!(regulators_should_spawn(&mut s, -300, 6, false, 3000.0)); assert!(!regulators_should_spawn(&mut s, -300, 6, false, 3000.0)); }
#[test] fn contract_killer_blocks_talon() { let mut s = Squad { done_once: false }; assert!(!talon_should_spawn(&mut s, 300, 10, true, 100.0)); }
```
Original scripts (OnLoad blocks; distance test uses <= 4000):
```
## FFHitSquadDCRegulatorControlSCRIPT
SCN FFHitSquadDCRegulatorControlSCRIPT
shortDoOnce
shortPlayerKarma
refMyParent
BEGIN OnLoad
set PlayerKarma to ( Player.GetAV Karma )
set MyParent to GetParentREF
if ( DoOnce == 0 )
if ( PlayerKarma <= KarmaEvil ) && ( Player.GetLevel >= 6 ) && ( Player.HasPerk Lawbringer == 0 )
if ( GetDistance Player <= 4000 )
MyParent.Enable
set DoOnce to 1
endif
endif
endif
END
## FFHitSquadDCTalonCompanyControlSCRIPT
SCN FFHitSquadDCTalonCompanyControlSCRIPT
shortDoOnce
shortPlayerKarma
refMyParent
BEGIN OnLoad
set PlayerKarma to ( Player.GetAV Karma ) 
set MyParent to GetParentREF
if ( DoOnce == 0 )
if ( PlayerKarma >= KarmaGood ) && ( Player.GetLevel >= 6  )&& ( Player.HasPerk ContractKiller == 0 )
if ( GetDistance Player <= 4000 )
MyParent.Enable
set DoOnce to 1
endif
endif
endif
END
```
