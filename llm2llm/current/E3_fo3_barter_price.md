# E3 - FO3 barter / price formula (Rust, std only)

Goal: a small Rust module for buy and sell prices from the Barter skill. Use public docs only (UESP "Fallout 3:Barter", GECK wiki "GetBarterGold"/GMST pages); put the source URL in a `//` comment above each formula. Unknown number: `// UNSURE: reason`; never invent a source.

Deliver ONE file named `fo3_barter.rs`. It must pass `rustc --edition 2021 --test fo3_barter.rs && ./fo3_barter` with no warnings, no crates, no unsafe.

Required signatures (exact; cond is 0.0..=1.0, barter is 0..=100):
```rust
pub struct PerkMods { pub master_trader: bool, pub black_widow_or_lady_killer: bool, pub child_at_heart: bool }
pub fn price_multiplier_buy(barter: u32, perks: &PerkMods) -> f32;
pub fn price_multiplier_sell(barter: u32, perks: &PerkMods) -> f32;
pub fn buy_price(base: u32, cond: f32, barter: u32, perks: &PerkMods) -> u32;   // what the player pays
pub fn sell_price(base: u32, cond: f32, barter: u32, perks: &PerkMods) -> u32;  // what the player gets
pub fn vendor_can_afford(vendor_caps: u32, price: u32) -> bool;
```

Real values from Fallout3.esm (GMST EDID = value). Use as `const`, exact names:
```
fBarterBuyBase  =  1.55     fBarterBuyMult  = -0.45
fBarterSellBase =  0.45     fBarterSellMult =  0.45
fAVDSkillBarterBase = 2     fItemConditionValueBase = 0   fItemConditionValueMult = 0.0316
```
(fBarterMin/fBarterMax do not exist in FO3.) Find in the docs how Base/Mult combine with the barter skill (for example Base + Mult * skill/100) and how condition scales the item value. If perk effects (Master Trader, Black Widow/Lady Killer, Child at Heart) change prices, add them; otherwise leave `// UNSURE`.

Tests to include (expected numbers; use UESP examples if it has them, else compute from your formula and say so in a comment):
1. buy_price(100, 1.0, 0, none) and buy_price(100, 1.0, 100, none): second must be lower than the first.
2. sell_price(100, 1.0, 0, none) < sell_price(100, 1.0, 100, none).
3. buy_price(100, 0.5, 50, none) < buy_price(100, 1.0, 50, none) (condition lowers the price).

Template of the comment style:
```
// source: https://fallout.fandom.com/wiki/Barter  (higher Barter lowers buy prices)
pub const F_BARTER_BUY_BASE: f32 = 1.55; // GMST fBarterBuyBase
```
