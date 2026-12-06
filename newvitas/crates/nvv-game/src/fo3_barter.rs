//! Fallout 3 GOTY barter and item pricing.
//!
//! FIXED by lead: GMST values verified in Fallout3.esm (f32 1.55/-0.45/0.45/0.45); consts held as f64 so .5 cases round half-up (132.5 -> 133). UNSURE whether the exe rounds in f32.
//!
//! Vanilla Fallout 3 GameSettings:
//!   fBarterBuyBase  =  1.55
//!   fBarterBuyMult  = -0.45
//!   fBarterSellBase =  0.45
//!   fBarterSellMult =  0.45
//!
//! Sources:
//!   https://geckwiki.com/index.php/Barter_System_Formula
//!   https://geckwiki.com/index.php/Item_Condition_And_Value
//!   https://fallout.fandom.com/wiki/Barter_(Fallout_3)
//!   https://fallout.fandom.com/wiki/Fallout_3_merchants
//!
//! IMPORTANT:
//!   fBarterMin and fBarterMax are UNSURE / NOT VERIFIED.
//!   They are not among the four vanilla barter GMSTs documented
//!   by the GECK Barter System Formula.
//!
//!   Speech, Intelligence, Black Widow, Lady Killer and Child at Heart
//!   have no verified direct general trading-price modifier.
//!
//!   Vendor inventory gold is actor-specific. There is no verified
//!   universal vendor gold limit implemented here.

/// Vanilla Fallout 3 barter GameSettings.
pub const F_BARTER_BUY_BASE: f64 = 1.55;
pub const F_BARTER_BUY_MULT: f64 = -0.45;
pub const F_BARTER_SELL_BASE: f64 = 0.45;
pub const F_BARTER_SELL_MULT: f64 = 0.45;

/// Item condition value exponent.
///
/// Source:
/// https://geckwiki.com/index.php/Item_Condition_And_Value
pub const F_ITEM_CONDITION_VALUE_EXP: f32 = 1.5;

/// Vanilla Master Trader discount.
///
/// Master Trader: 25% lower item purchase costs.
///
/// Perk FormID: 00031DB8
/// Source:
/// https://fallout.fandom.com/wiki/Fallout_3_perks
pub const MASTER_TRADER_MULT: f32 = 0.75;

/// Price-related perk modifiers.
///
/// Other perks are deliberately excluded until a direct
/// general trading-price effect is verified.
#[derive(Debug, Clone, Copy, Default)]
pub struct PerkMods {
    /// Master Trader: 25% reduction in purchase price.
    pub master_trader: bool,
}

/// Calculate condition-adjusted item value.
///
/// `cond` is a fraction from 0.0 to 1.0.
///
/// Formula:
///     value = base_value * condition^1.5
///
/// The result is floored to an integer, matching the documented
/// displayed item value calculation.
///
/// Source:
/// https://geckwiki.com/index.php/Item_Condition_And_Value
fn condition_value(base: u32, cond: f32) -> f64 {
    let condition = if cond.is_finite() {
        cond.clamp(0.0, 1.0)
    } else {
        0.0
    };

    let multiplier = condition.powf(F_ITEM_CONDITION_VALUE_EXP);

    (base as f64 * multiplier as f64).floor()
}

/// Round a floating-point cap amount to the nearest integer.
///
/// Fallout 3 barter documentation specifies rounding at the
/// end of the price calculation.
fn round_caps(value: f64) -> u32 {
    if !value.is_finite() || value <= 0.0 {
        return 0;
    }

    value.round().min(u32::MAX as f64) as u32
}

/// Calculate the player's purchase price from a vendor.
///
/// Parameters:
/// - `base`: item's unmodified base value.
/// - `cond`: item condition, 0.0 through 1.0.
/// - `barter`: player's Barter skill.
/// - `perks`: applicable purchase-price perks.
///
/// Formula:
///
///     ItemValue = BaseValue * Condition^1.5
///
///     BuyPrice = ItemValue *
///         (fBarterBuyBase + Barter * fBarterBuyMult / 100)
///
///     Master Trader applies a 0.75 multiplier.
///
/// The vanilla Barter formula has a minimum price equal to
/// the current item value before perk-entry-point modifiers.
///
/// Source:
/// https://geckwiki.com/index.php/Barter_System_Formula
pub fn buy_price(
    base: u32,
    cond: f32,
    barter: u32,
    perks: &PerkMods,
) -> u32 {
    let item_value = condition_value(base, cond);

    if item_value <= 0.0 {
        return 0;
    }

    let skill = barter.min(100) as f64;

    let multiplier = F_BARTER_BUY_BASE
        + skill * F_BARTER_BUY_MULT / 100.0;

    // GECK: purchase price cannot be lower than item value.
    let price = item_value.max(item_value * multiplier);

    // Master Trader: 25% purchase discount.
    let price = if perks.master_trader {
        price * MASTER_TRADER_MULT as f64
    } else {
        price
    };

    round_caps(price)
}

/// Calculate the player's selling price to a vendor.
///
/// Parameters:
/// - `base`: item's unmodified base value.
/// - `cond`: item condition, 0.0 through 1.0.
/// - `barter`: player's Barter skill.
/// - `perks`: applicable perk modifiers.
///
/// Formula:
///
///     ItemValue = BaseValue * Condition^1.5
///
///     SellPrice = ItemValue *
///         (fBarterSellBase + Barter * fBarterSellMult / 100)
///
/// The selling price cannot exceed the current item value.
///
/// Master Trader has no documented selling-price effect.
///
/// Source:
/// https://geckwiki.com/index.php/Barter_System_Formula
pub fn sell_price(
    base: u32,
    cond: f32,
    barter: u32,
    _perks: &PerkMods,
) -> u32 {
    let item_value = condition_value(base, cond);

    if item_value <= 0.0 {
        return 0;
    }

    let skill = barter.min(100) as f64;

    let multiplier = F_BARTER_SELL_BASE
        + skill * F_BARTER_SELL_MULT / 100.0;

    let price = (item_value * multiplier).min(item_value);

    round_caps(price)
}

/// Check whether a vendor has enough caps to purchase an item.
///
/// This checks available vendor gold only.
///
/// It does not model:
/// - Merchant-specific inventory limits.
/// - Merchant gold regeneration.
/// - Merchant restocking.
/// - Merchant inventory category restrictions.
///
/// Source:
/// https://fallout.fandom.com/wiki/Fallout_3_merchants
pub fn vendor_can_afford(
    vendor_gold: u32,
    price: u32,
) -> bool {
    vendor_gold >= price
}

// -----------------------------------------------------------------------------
// Merchant mechanics documentation
// -----------------------------------------------------------------------------

/// Merchant restocking:
///
/// Fallout 3 merchants generally restock at 00:00 on Sunday
/// and Wednesday.
///
/// Service-only merchants do not follow the normal inventory
/// restocking behavior.
///
/// Merchant inventories and caps are actor-specific.
///
/// Source:
/// https://fallout.fandom.com/wiki/Fallout_3_merchants
///
/// No universal vendor gold limit is asserted here.
///
/// Stolen / owned items:
///
/// UNSURE: No verified general barter-price multiplier for
/// stolen ownership status has been identified.
///
/// Ownership and theft-related behavior should be handled
/// separately from the general barter price calculation.
///
/// Speech / Intelligence:
///
/// No verified direct general barter-price multiplier.
///
/// Black Widow / Lady Killer:
///
/// No verified general barter-price multiplier.
///
/// Child at Heart:
///
/// No verified general barter-price multiplier.

// -----------------------------------------------------------------------------
// Tests
// -----------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const EPS: f64 = 0.0001;

    #[test]
    fn vanilla_gmst_values() {
        assert!((F_BARTER_BUY_BASE - 1.55).abs() < EPS);
        assert!((F_BARTER_BUY_MULT + 0.45).abs() < EPS);
        assert!((F_BARTER_SELL_BASE - 0.45).abs() < EPS);
        assert!((F_BARTER_SELL_MULT - 0.45).abs() < EPS);
    }

    #[test]
    fn barter_zero() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, 1.0, 0, &perks), 155);
        assert_eq!(sell_price(100, 1.0, 0, &perks), 45);
    }

    #[test]
    fn barter_fifty() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, 1.0, 50, &perks), 133);
        assert_eq!(sell_price(100, 1.0, 50, &perks), 68);
    }

    #[test]
    fn barter_one_hundred() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, 1.0, 100, &perks), 110);
        assert_eq!(sell_price(100, 1.0, 100, &perks), 90);
    }

    #[test]
    fn condition_fifty_percent() {
        let perks = PerkMods::default();

        // 100 * 0.5^1.5 = 35.355...
        // Condition-adjusted item value = 35.

        assert_eq!(buy_price(100, 0.5, 0, &perks), 54);
        assert_eq!(sell_price(100, 0.5, 0, &perks), 16);
    }

    #[test]
    fn condition_one_hundred_percent() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, 1.0, 100, &perks), 110);
        assert_eq!(sell_price(100, 1.0, 100, &perks), 90);
    }

    #[test]
    fn master_trader_purchase_discount() {
        let perks = PerkMods {
            master_trader: true,
        };

        assert_eq!(buy_price(100, 1.0, 0, &perks), 116);
        assert_eq!(buy_price(100, 1.0, 100, &perks), 83);

        // Master Trader does not modify selling prices.
        assert_eq!(sell_price(100, 1.0, 100, &perks), 90);
    }

    #[test]
    fn broken_item_has_zero_value() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, 0.0, 100, &perks), 0);
        assert_eq!(sell_price(100, 0.0, 100, &perks), 0);
    }

    #[test]
    fn condition_is_clamped() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, 2.0, 0, &perks), 155);
        assert_eq!(sell_price(100, -1.0, 100, &perks), 0);
    }

    #[test]
    fn barter_is_capped_at_one_hundred() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, 1.0, 150, &perks), 110);
        assert_eq!(sell_price(100, 1.0, 150, &perks), 90);
    }

    #[test]
    fn vendor_affordability() {
        assert!(vendor_can_afford(100, 100));
        assert!(vendor_can_afford(150, 100));
        assert!(!vendor_can_afford(99, 100));
        assert!(vendor_can_afford(0, 0));
        assert!(!vendor_can_afford(0, 1));
    }

    #[test]
    fn invalid_condition_is_safe() {
        let perks = PerkMods::default();

        assert_eq!(buy_price(100, f32::NAN, 50, &perks), 0);
        assert_eq!(sell_price(100, f32::INFINITY, 50, &perks), 0);
    }
}
