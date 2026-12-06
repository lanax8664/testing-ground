// Fallout 3 barter and item-condition pricing.
// Formulas and default settings are documented by the GECK wiki and UESP/Fallout Wiki.

#![allow(non_upper_case_globals)]

// source: https://geckwiki.com/index.php/Barter_System_Formula
// Buying price multiplier = fBarterBuyBase + Barter * fBarterBuyMult / 100.
pub const fBarterBuyBase: f32 = 1.55;
// source: https://geckwiki.com/index.php/Barter_System_Formula
pub const fBarterBuyMult: f32 = -0.45;

// source: https://geckwiki.com/index.php/Barter_System_Formula
// Selling price multiplier = fBarterSellBase + Barter * fBarterSellMult / 100.
pub const fBarterSellBase: f32 = 0.45;
// source: https://geckwiki.com/index.php/Barter_System_Formula
pub const fBarterSellMult: f32 = 0.45;

// source: https://geckwiki.com/index.php?title=GameSetting
// GMST is a Barter actor-value base setting; not an additional price-formula term.
pub const fAVDSkillBarterBase: f32 = 2.0;

// source: https://geckwiki.com/index.php?title=Item_Condition_And_Value
// Item value multiplier = Base + (1 - Base) * Mult * (condition_percent / 10)^Exp.
pub const fItemConditionValueBase: f32 = 0.0;
// source: https://geckwiki.com/index.php?title=Item_Condition_And_Value
pub const fItemConditionValueMult: f32 = 0.0316;
// source: https://geckwiki.com/index.php?title=Item_Condition_And_Value
pub const fItemConditionValueExp: f32 = 1.5; // UNSURE: no GMST of this name in Fallout3.esm (checked); exponent from GECK page only

// source: https://fallout.fandom.com/wiki/Barter_(Fallout_3)
// Master Trader reduces prices paid to vendors by 25%; it does not increase sale proceeds.
pub const MASTER_TRADER_BUY_MULT: f32 = 0.75;

// Black Widow/Lady Killer and Child at Heart are not documented as barter-price modifiers.
// UNSURE: no price effect is documented; these flags are retained for API compatibility.

pub struct PerkMods {
    pub master_trader: bool,
    pub black_widow_or_lady_killer: bool,
    pub child_at_heart: bool,
}

// source: https://geckwiki.com/index.php/Barter_System_Formula
// GECK formula: Buy = Item Value * (fBarterBuyBase + Barter * fBarterBuyMult / 100).
// Master Trader's 25% purchase discount is applied as a separate buy-price modifier.
pub fn price_multiplier_buy(barter: u32, perks: &PerkMods) -> f32 {
    let skill = barter.min(100) as f32;
    let base = fBarterBuyBase + skill * fBarterBuyMult / 100.0;
    if perks.master_trader {
        base * MASTER_TRADER_BUY_MULT
    } else {
        base
    }
}

// source: https://geckwiki.com/index.php/Barter_System_Formula
// GECK formula: Sell = Item Value * (fBarterSellBase + Barter * fBarterSellMult / 100).
pub fn price_multiplier_sell(barter: u32, _perks: &PerkMods) -> f32 {
    let skill = barter.min(100) as f32;
    fBarterSellBase + skill * fBarterSellMult / 100.0
}

// source: https://geckwiki.com/index.php?title=Item_Condition_And_Value
// Condition value = Base + (1 - Base) * Mult * (Item Health Perc / 10)^Exp.
// cond is a 0..=1 condition fraction, so Item Health Perc / 10 = cond * 10.
// source: https://geckwiki.com/index.php/Barter_System_Formula
// Buying price is not allowed below the current condition-adjusted item value.
pub fn buy_price(base: u32, cond: f32, barter: u32, perks: &PerkMods) -> u32 {
    let condition = cond.clamp(0.0, 1.0);
    let condition_mult = fItemConditionValueBase
        + (1.0 - fItemConditionValueBase)
            * fItemConditionValueMult
            * (condition * 10.0).powf(fItemConditionValueExp);
    let item_value = base as f32 * condition_mult;
    let raw_price = item_value * price_multiplier_buy(barter, perks);
    raw_price.max(item_value).round().clamp(0.0, u32::MAX as f32) as u32
}

// source: https://geckwiki.com/index.php?title=Item_Condition_And_Value
// Condition value = Base + (1 - Base) * Mult * (Item Health Perc / 10)^Exp.
// cond is a 0..=1 condition fraction, so Item Health Perc / 10 = cond * 10.
// source: https://geckwiki.com/index.php/Barter_System_Formula
// Selling price is not allowed above the current condition-adjusted item value.
pub fn sell_price(base: u32, cond: f32, barter: u32, perks: &PerkMods) -> u32 {
    let condition = cond.clamp(0.0, 1.0);
    let condition_mult = fItemConditionValueBase
        + (1.0 - fItemConditionValueBase)
            * fItemConditionValueMult
            * (condition * 10.0).powf(fItemConditionValueExp);
    let item_value = base as f32 * condition_mult;
    let raw_price = item_value * price_multiplier_sell(barter, perks);
    raw_price.min(item_value).round().clamp(0.0, u32::MAX as f32) as u32
}

// source: https://geckwiki.com/index.php?title=SetBarterGold
// Fallout 3 merchant caps are held in the merchant's container; this helper
// answers only whether the available cap balance covers the proposed price.
pub fn vendor_can_afford(vendor_caps: u32, price: u32) -> bool {
    vendor_caps >= price
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_perks() -> PerkMods {
        PerkMods {
            master_trader: false,
            black_widow_or_lady_killer: false,
            child_at_heart: false,
        }
    }

    #[test]
    fn higher_barter_reduces_buy_price() {
        let perks = no_perks();
        // Expected direction computed from the documented GECK formula.
        let low = buy_price(100, 1.0, 0, &perks);
        let high = buy_price(100, 1.0, 100, &perks);
        assert!(high < low);
    }

    #[test]
    fn higher_barter_increases_sell_price() {
        let perks = no_perks();
        // Expected direction computed from the documented GECK formula.
        assert!(sell_price(100, 1.0, 0, &perks) < sell_price(100, 1.0, 100, &perks));
    }

    #[test]
    fn lower_condition_reduces_price() {
        let perks = no_perks();
        // Expected direction computed from the documented GECK condition-value formula.
        assert!(buy_price(100, 0.5, 50, &perks) < buy_price(100, 1.0, 50, &perks));
    }

    #[test]
    fn master_trader_discount_applies_to_buying_only() {
        let perks = PerkMods {
            master_trader: true,
            black_widow_or_lady_killer: false,
            child_at_heart: false,
        };
        let none = no_perks();
        assert!(buy_price(100, 1.0, 0, &perks) < buy_price(100, 1.0, 0, &none));
        assert_eq!(
            sell_price(100, 1.0, 50, &perks),
            sell_price(100, 1.0, 50, &none)
        );
    }

    #[test]
    fn vendor_caps_cover_price() {
        assert!(vendor_can_afford(100, 100));
        assert!(!vendor_can_afford(99, 100));
    }

    #[test]
    fn multipliers_match_gmst_values() {
        let n = no_perks();
        assert!((price_multiplier_buy(0, &n) - 1.55).abs() < 1e-5);
        assert!((price_multiplier_buy(50, &n) - 1.325).abs() < 1e-5);
        assert!((price_multiplier_sell(100, &n) - 0.9).abs() < 1e-5);
        assert!((price_multiplier_sell(0, &n) - 0.45).abs() < 1e-5);
        // barter above 100 is capped
        assert_eq!(price_multiplier_buy(250, &n), price_multiplier_buy(100, &n));
    }

    #[test]
    fn broken_item_is_worth_nothing() {
        assert_eq!(buy_price(100, 0.0, 50, &no_perks()), 0);
        assert_eq!(sell_price(100, 0.0, 50, &no_perks()), 0);
    }
}
