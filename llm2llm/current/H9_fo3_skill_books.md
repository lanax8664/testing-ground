# H9 - FO3 skill books and the Comprehension perk as Rust

Goal: turn the 13 skill-book records and the perk entry point "Adjust Book Skill Points" into Rust, so reading a skill book raises the skill exactly like the original.

Deliver ONE file named `fo3_skill_books.rs` (Rust 2021, std only, no crates, no Python), checked with `rustc --edition 2021 --test fo3_skill_books.rs`; exact signatures below; a doc comment per function naming the source (UESP "Fallout 3:Skill Books", Fallout wiki "Skill book", GECK wiki Perk entry points, xEdit fopdoc); 3 `#[test]`s (3rd: Comprehension adds the entry value, hand-computed in a comment). Undecidable part: most normal choice marked `// CHOICE: <why>`. No game text.

```rust
/// (edid, form id, BOOK DATA skill name as in the ESM)
pub const SKILL_BOOKS: [(&str, u32, &str); 13] = [ /* fill from the table below */ ];
/// BOOK edid -> skill name ("Guns" = Small Guns in the ESM), None for other books.
pub fn skill_of_book(edid: &str) -> Option<&'static str>
/// Skill points one read adds: base points (public docs), plus the Comprehension entry value if the perk is owned.
pub fn book_points(has_comprehension: bool) -> u32
/// New skill value after reading, capped at `cap` (100).
pub fn read_book(skill: u32, has_comprehension: bool, cap: u32) -> u32
```
Real data (Fallout3.esm, decoded by us). BOOK edid | form id | DATA skill, value (caps), weight; the books carry no script:
```
BookSkillExplosives 0x0006A80C Explosives 50 2.0
BookSkillBigGuns 0x00034048 Big Guns 50 2.0
BookSkillLockpicking 0x00034046 Lockpick 50 2.0
BookSkillSneak 0x00034045 Sneak 50 2.0
BookSkillSpeech 0x00034044 Speech 50 2.0
BookSkillMedicine 0x00034043 Medicine 50 2.0
BookSkillBarter 0x00034042 Barter 50 2.0
BookSkillEnergyWeapons 0x00034041 Energy Weapons 50 2.0
BookSkillMelee 0x00034040 Melee Weapons 50 2.0
BookSkillUnarmed 0x0003403F Unarmed 50 2.0
BookSkillSmallGuns 0x0003403E Guns 50 2.0
BookSkillRepair 0x0003403D Repair 50 2.0
BookSkillScience 0x0003403C Science 50 2.0
```
Perk Comprehension 0x00031DE1: min level 4, 1 rank, entry point "Adjust Book Skill Points", function 2, value (float, EPFD bytes 00 00 80 3F) = 1.0. (Which function is 2 - add, multiply, set - is for you to say, with source.) Tests template (write the 3rd):
```rust
#[test] fn plain_book_raises_skill() { assert_eq!(read_book(40, false, 100), 40 + book_points(false)); }
#[test] fn skill_capped() { assert_eq!(read_book(99, true, 100), 100); }
```
