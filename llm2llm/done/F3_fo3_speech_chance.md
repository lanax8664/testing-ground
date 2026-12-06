# F3 - FO3 speech challenge success chance on the REAL GMSTs (Rust)

Goal: give the speech-challenge chance and auto-success rule as Rust, using only the real GMSTs below (our older table `newvitas/data/fo3/dialogue.toml` guessed 15 GMST names that do not exist).

Deliver ONE file named `fo3_speech.rs` (Rust 2021, `std` only, no crates, no Python), compiled with `rustc --edition 2021 --test fo3_speech.rs`, exact signatures below, a doc comment per function naming the source URL (GECK wiki "Speech Formula (Fallout 3)", UESP "Fallout 3:Speech", Fallout wiki "Speech (Fallout 3)"), 3 `#[test]`s. Undocumented part: most normal choice marked `// CHOICE: <why>`. No game text.

## REAL GMSTs in Fallout3.esm (decoded)
fSpeechChallengeDispositionBase=30  fSpeechChallengeDispositionMultiplier=1  fSpeechChallengeMultiplier=2
fSpeechChallengeFailureBase=5  fSpeechChallengeFailureMultiplier=20  fSpeechAutoSuccessThreshold=0.9
iSpeechChallengeDifficultyVeryEasy=10  ...Easy=40  ...Average=55  ...Hard=70  ...VeryHard=80
fAVDSkillSpeechBase=2  fAIDefaultSpeechMult=0.15  iXPRewardSpeechChallengeVeryEasy=5  fSpeechDelay=0.17
INFO DNAM difficulty enum (Speech Challenge): 0 Very Easy, 1 Easy, 2 Average, 3 Hard, 4 Very Hard (confirm the order from the source; say if different).

## Signatures (keep exactly)
```rust
pub struct Gmst { pub disp_base: f32, pub disp_mult: f32, pub challenge_mult: f32, pub fail_base: f32,
  pub fail_mult: f32, pub auto_success: f32, pub diff: [i32; 5] /* VeryEasy..VeryHard */ }
impl Gmst { pub fn fo3() -> Gmst }  // the values above
/// Success chance in percent 0..=100 for a speech challenge of `difficulty` (0..=4) at NPC disposition 0..=100 and Speech skill 0..=100.
pub fn challenge_chance(g: &Gmst, difficulty: u8, disposition: f32, speech: f32) -> f32
/// True if the challenge succeeds with no roll (chance fraction >= fSpeechAutoSuccessThreshold).
pub fn auto_success(g: &Gmst, chance_percent: f32) -> bool
/// Resolve a roll in 0.0..1.0: Ok(()) success; Err(penalty) on failure (disposition drop, per the failure GMSTs).
pub fn resolve(g: &Gmst, chance_percent: f32, roll: f32) -> Result<(), f32>
```
## Tests, template (2 filled rows; write the 3rd yourself and hand-compute it in a comment)
```rust
#[test] fn defaults_are_real() { let g = Gmst::fo3(); assert_eq!(g.disp_base, 30.0); assert_eq!(g.diff[2], 55); }
#[test] fn chance_is_percent() { let c = challenge_chance(&Gmst::fo3(), 2, 50.0, 50.0); assert!((0.0..=100.0).contains(&c)); }
```
