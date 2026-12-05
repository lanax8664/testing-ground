//! Fallout: New Vegas barter prices and transaction balance.
//!
//! This module contains the GMST-driven part of BarterMenu's price path and
//! its offer-balance/caps rules. `GetSortValue` runs additional native float
//! pair helpers after the candidates produced here; those helpers are not
//! translated in nv-rs, so these are explicitly pre-pair candidates rather
//! than a claim of bit-exact final sort prices.

use crate::qpack::Qpack;
use std::fmt;

/// Fallout's Barter actor-value index (`0x20`, also index 32 in AV storage).
pub const AV_BARTER: usize = 0x20;

/// Form types whose item prices bypass `fBuyMult`/`fSellMult` in GetSortValue.
pub const FORM_TYPE_BARTER_EXEMPT_A: u32 = 0x6c;
pub const FORM_TYPE_BARTER_EXEMPT_B: u32 = 0x74;

const GMST_BARTER_BUY_BASE: &str = "fBarterBuyBase";
const GMST_BARTER_BUY_MULT: &str = "fBarterBuyMult";
const GMST_BARTER_SELL_BASE: &str = "fBarterSellBase";
const GMST_BARTER_SELL_MULT: &str = "fBarterSellMult";
const GMST_CONDITION_BASE: &str = "fItemConditionValueBase";
const GMST_CONDITION_MULT: &str = "fItemConditionValueMult";
const GMST_CONDITION_EXP: &str = "fItemConditionValueExp";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarterError {
    MissingGmst(&'static str),
    NonFiniteGmst(&'static str),
}

impl fmt::Display for BarterError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingGmst(name) => write!(f, "missing float GMST {name}"),
            Self::NonFiniteGmst(name) => write!(f, "non-finite float GMST {name}"),
        }
    }
}

impl std::error::Error for BarterError {}

/// The seven GameSettings used by the documented vanilla barter/value formula.
/// Values are always read from the active game data; no defaults are silently
/// substituted when a GMST is absent.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarterSettings {
    pub barter_buy_base: f32,
    pub barter_buy_mult: f32,
    pub barter_sell_base: f32,
    pub barter_sell_mult: f32,
    pub item_condition_value_base: f32,
    pub item_condition_value_mult: f32,
    pub item_condition_value_exp: f32,
}

impl BarterSettings {
    pub fn from_qpack(pack: &Qpack<'_>) -> Result<Self, BarterError> {
        Self::from_lookup(&|name: &str| pack.gmst_f32(name))
    }

    /// Construct from a chained GMST source (for example QPK first, then the
    /// separately loaded GMS1 table), matching ActorValueSettings' API style.
    pub fn from_lookup(lookup: &dyn Fn(&str) -> Option<f32>) -> Result<Self, BarterError> {
        Ok(Self {
            barter_buy_base: required_gmst(lookup, GMST_BARTER_BUY_BASE)?,
            barter_buy_mult: required_gmst(lookup, GMST_BARTER_BUY_MULT)?,
            barter_sell_base: required_gmst(lookup, GMST_BARTER_SELL_BASE)?,
            barter_sell_mult: required_gmst(lookup, GMST_BARTER_SELL_MULT)?,
            item_condition_value_base: required_gmst(lookup, GMST_CONDITION_BASE)?,
            item_condition_value_mult: required_gmst(lookup, GMST_CONDITION_MULT)?,
            item_condition_value_exp: required_gmst(lookup, GMST_CONDITION_EXP)?,
        })
    }

    /// GECK multiplier formula. `player_barter_skill` is the player's
    /// clamped Barter AV (0x20); merchant Barter is not an input in vanilla.
    pub fn multipliers(&self, player_barter_skill: f32) -> BarterMultipliers {
        BarterMultipliers {
            buy: self.barter_buy_base
                + (player_barter_skill * self.barter_buy_mult) / 100.0,
            sell: self.barter_sell_base
                + (player_barter_skill * self.barter_sell_mult) / 100.0,
        }
    }
}

fn required_gmst(
    lookup: &dyn Fn(&str) -> Option<f32>,
    name: &'static str,
) -> Result<f32, BarterError> {
    let value = lookup(name).ok_or(BarterError::MissingGmst(name))?;
    if !value.is_finite() {
        return Err(BarterError::NonFiniteGmst(name));
    }
    Ok(value)
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarterMultipliers {
    pub buy: f32,
    pub sell: f32,
}

/// Item data needed by the condition/value part of the native price path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarterItem {
    pub base_value: f32,
    /// Current health as a percentage of maximum condition, not 0.0..1.0.
    pub condition_percent: f32,
    /// Native `FORM_TYPE` value.
    pub form_type: u32,
}

impl BarterItem {
    /// `Item Value * (base + (1 - base) * mult * (health_percent / 10)^exp)`.
    /// The condition percentage is not clamped here; the caller supplies the
    /// item's current percentage as the engine reports it.
    pub fn current_value(self, settings: &BarterSettings) -> f32 {
        let condition_curve = (self.condition_percent / 10.0)
            .powf(settings.item_condition_value_exp);
        let condition_multiplier = settings.item_condition_value_base
            + (1.0 - settings.item_condition_value_base)
                * settings.item_condition_value_mult
                * condition_curve;
        self.base_value * condition_multiplier
    }
}

/// Formula-stage values returned by `GetSortValue` before the native float
/// pair helpers (`0x004BD510`, then `0x00404010` or `0x0040EBD0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarterPriceCandidates {
    pub item_value: f32,
    /// Includes the buy-side Calculate Buy Price perk entry point (EP 0x11).
    pub buy_after_perk_before_float_pair: f32,
    /// Sell path has no Calculate Buy Price perk entry point.
    pub sell_before_float_pair: f32,
}

/// Compute the GECK formula stages used by BarterMenu.
///
/// `apply_buy_price_perk` models native entry point 0x11; use an adapter that
/// runs the player's entry point, or `|price| price` when no perk changes it.
/// The result is `None` when the condition-adjusted item value is below zero,
/// matching GetSortValue's -1.0 sentinel path.
pub fn calculate_price_candidates<F>(
    item: BarterItem,
    settings: &BarterSettings,
    player_barter_skill: f32,
    discount_percent: i32,
    apply_buy_price_perk: F,
) -> Option<BarterPriceCandidates>
where
    F: FnOnce(f32) -> f32,
{
    let item_value = item.current_value(settings);
    if item_value < 0.0 {
        return None;
    }

    let multipliers = settings.multipliers(player_barter_skill);
    let (buy_scale, sell_scale) = match item.form_type {
        FORM_TYPE_BARTER_EXEMPT_A | FORM_TYPE_BARTER_EXEMPT_B => (1.0, 1.0),
        _ => (multipliers.buy, multipliers.sell),
    };

    // The native path stores the multiplied value as f32 before applying its
    // double-precision discount factor, then stores f32 again.
    let mut buy = (f64::from(item_value) * f64::from(buy_scale)) as f32;
    let mut sell = (f64::from(item_value) * f64::from(sell_scale)) as f32;
    let discount = f64::from(discount_percent.clamp(-100, 100).abs()) / 100.0;
    let discount = if discount_percent.clamp(-100, 100) < 0 {
        -discount
    } else {
        discount
    };
    let buy_factor = 1.0 - discount;
    let sell_factor = 1.0 + discount;
    buy = (f64::from(buy) * buy_factor) as f32;
    sell = (f64::from(sell) * sell_factor) as f32;

    Some(BarterPriceCandidates {
        item_value,
        buy_after_perk_before_float_pair: apply_buy_price_perk(buy),
        sell_before_float_pair: sell,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarterSide {
    /// The player list: player is offering items to the merchant; positive balance.
    PlayerList,
    /// The vendor list: player is taking items from the merchant; negative balance.
    VendorList,
}

/// The live money side of a barter offer. Inventory/list membership remains
/// owned by the caller; `can_trade` receives whether either native transaction
/// list is non-empty, exactly as ItemSelectCallback checks them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarterOffer {
    balance: f32,
    player_caps: i32,
    vendor_caps: i32,
}

impl BarterOffer {
    pub const fn new(player_caps: i32, vendor_caps: i32) -> Self {
        Self {
            balance: 0.0,
            player_caps,
            vendor_caps,
        }
    }

    pub const fn balance(&self) -> f32 {
        self.balance
    }

    pub const fn player_caps(&self) -> i32 {
        self.player_caps
    }

    pub const fn vendor_caps(&self) -> i32 {
        self.vendor_caps
    }

    pub fn update_caps(&mut self, player_caps: i32, vendor_caps: i32) {
        self.player_caps = player_caps;
        self.vendor_caps = vendor_caps;
    }

    /// Add `count` units at the final native GetSortValue price. A player-list
    /// item adds to the amount owed to the player; a vendor-list item subtracts.
    /// Count zero is the native callback's no-op case.
    pub fn add_item(&mut self, side: BarterSide, unit_sort_price: f32, count: i32) -> bool {
        self.adjust_item(side, unit_sort_price, count, true)
    }

    /// Remove `count` units from the offer, reversing the same signed amount
    /// that AddTransactItem contributed.
    pub fn remove_item(&mut self, side: BarterSide, unit_sort_price: f32, count: i32) -> bool {
        self.adjust_item(side, unit_sort_price, count, false)
    }

    fn adjust_item(
        &mut self,
        side: BarterSide,
        unit_sort_price: f32,
        count: i32,
        adding: bool,
    ) -> bool {
        if count == 0 {
            return false;
        }
        let side_sign = match side {
            BarterSide::PlayerList => 1.0,
            BarterSide::VendorList => -1.0,
        };
        let operation_sign = if adding { side_sign } else { -side_sign };
        // ItemSelectCallback uses x87 double intermediates and stores the
        // updated amount back to a float at the end of the calculation.
        let next = f64::from(unit_sort_price) * operation_sign * f64::from(count)
            + f64::from(self.balance);
        self.balance = next as f32;
        true
    }

    /// Native rule: an empty pair of transaction lists disables the action;
    /// otherwise a positive balance is affordable regardless of vendor caps,
    /// while a zero/negative balance requires the player to cover its negation.
    /// NaN is not affordable, matching the native unordered comparisons.
    pub fn can_trade(&self, has_transaction_items: bool) -> bool {
        if !has_transaction_items {
            return false;
        }
        let amount = f64::from(self.balance);
        amount > 0.0
            || (amount <= 0.0 && -amount <= f64::from(self.player_caps))
    }

    /// The amount display is dimmed, but trade remains enabled, when the
    /// merchant owes more than the vendor currently has in caps.
    pub fn vendor_amount_is_dimmed(&self) -> bool {
        f64::from(self.balance) > 0.0
            && f64::from(self.balance) > f64::from(self.vendor_caps)
    }

    /// CompleteTransaction bounds the positive, already-rounded amount by
    /// vendor caps before removing the caps from the vendor container.
    /// `rounded_amount` must be the native whole-cap conversion of the balance.
    pub fn vendor_payout(&self, rounded_amount: i32) -> i32 {
        rounded_amount.min(self.vendor_caps)
    }

    pub fn clear(&mut self) {
        self.balance = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> BarterSettings {
        BarterSettings {
            barter_buy_base: 1.55,
            barter_buy_mult: -0.45,
            barter_sell_base: 0.45,
            barter_sell_mult: 0.45,
            item_condition_value_base: 1.0,
            item_condition_value_mult: 0.0316,
            item_condition_value_exp: 1.5,
        }
    }

    fn item(form_type: u32) -> BarterItem {
        BarterItem {
            base_value: 100.0,
            condition_percent: 100.0,
            form_type,
        }
    }

    #[test]
    fn settings_read_exact_seven_gmsts_and_reject_missing_or_non_finite() {
        let loaded = BarterSettings::from_lookup(&|name| match name {
            "fBarterBuyBase" => Some(1.55),
            "fBarterBuyMult" => Some(-0.45),
            "fBarterSellBase" => Some(0.45),
            "fBarterSellMult" => Some(0.45),
            "fItemConditionValueBase" => Some(0.0),
            "fItemConditionValueMult" => Some(0.0316),
            "fItemConditionValueExp" => Some(1.5),
            _ => None,
        })
        .unwrap();
        assert_eq!(loaded.barter_buy_base, 1.55);
        assert_eq!(loaded.item_condition_value_exp, 1.5);

        let missing = BarterSettings::from_lookup(&|name| {
            (name != "fBarterSellMult").then_some(1.0)
        });
        assert_eq!(missing, Err(BarterError::MissingGmst("fBarterSellMult")));

        let non_finite = BarterSettings::from_lookup(&|name| {
            if name == "fItemConditionValueExp" { Some(f32::NAN) } else { Some(1.0) }
        });
        assert_eq!(non_finite, Err(BarterError::NonFiniteGmst("fItemConditionValueExp")));
    }

    #[test]
    fn condition_value_uses_health_percentage_curve() {
        let mut settings = settings();
        settings.item_condition_value_base = 0.0;
        let half = BarterItem {
            condition_percent: 50.0,
            ..item(0x20)
        }
        .current_value(&settings);
        assert!((half - 35.329_874).abs() < 0.0001);

        let full = item(0x20).current_value(&settings);
        assert!((full - 99.927_97).abs() < 0.001);
    }

    #[test]
    fn player_skill_and_discount_drive_buy_and_sell_candidates() {
        let mut settings = settings();
        settings.item_condition_value_base = 1.0;
        let price = calculate_price_candidates(
            item(0x20),
            &settings,
            50.0,
            20,
            |buy| buy + 5.0,
        )
        .unwrap();
        assert_eq!(price.item_value, 100.0);
        assert!((price.buy_after_perk_before_float_pair - 111.0).abs() < 0.0001);
        assert!((price.sell_before_float_pair - 81.0).abs() < 0.0001);
    }

    #[test]
    fn two_native_form_types_bypass_buy_sell_multipliers() {
        let settings = settings();
        for form_type in [FORM_TYPE_BARTER_EXEMPT_A, FORM_TYPE_BARTER_EXEMPT_B] {
            let price = calculate_price_candidates(
                item(form_type),
                &settings,
                0.0,
                0,
                |buy| buy,
            )
            .unwrap();
            assert_eq!(price.buy_after_perk_before_float_pair, 100.0);
            assert_eq!(price.sell_before_float_pair, 100.0);
        }
    }

    #[test]
    fn native_discount_is_bounded_to_minus_one_hundred_through_one_hundred() {
        let settings = settings();
        let positive = calculate_price_candidates(item(0x20), &settings, 0.0, 500, |buy| buy)
            .unwrap();
        assert_eq!(positive.buy_after_perk_before_float_pair, 0.0);
        assert_eq!(positive.sell_before_float_pair, 90.0);

        let negative = calculate_price_candidates(item(0x20), &settings, 0.0, -500, |buy| buy)
            .unwrap();
        assert_eq!(negative.buy_after_perk_before_float_pair, 310.0);
        assert_eq!(negative.sell_before_float_pair, 0.0);
    }

    #[test]
    fn negative_item_value_uses_native_unpriced_sentinel_path() {
        let negative = BarterItem { base_value: -1.0, ..item(0x20) };
        assert!(calculate_price_candidates(negative, &settings(), 50.0, 0, |buy| buy).is_none());
    }

    #[test]
    fn offer_balance_sign_affordability_and_vendor_payout_match_native() {
        let mut offer = BarterOffer::new(25, 15);
        assert!(offer.add_item(BarterSide::PlayerList, 40.0, 1));
        assert_eq!(offer.balance(), 40.0);
        assert!(offer.can_trade(true));
        assert!(offer.vendor_amount_is_dimmed());
        assert_eq!(offer.vendor_payout(40), 15);

        assert!(offer.remove_item(BarterSide::PlayerList, 10.0, 1));
        assert_eq!(offer.balance(), 30.0);
        assert!(offer.add_item(BarterSide::VendorList, 35.0, 1));
        assert_eq!(offer.balance(), -5.0);
        assert!(offer.can_trade(true));
        assert!(!offer.vendor_amount_is_dimmed());
        assert_eq!(offer.vendor_payout(10), 10);
    }

    #[test]
    fn player_must_cover_negative_balance_and_offer_must_be_nonempty() {
        let mut offer = BarterOffer::new(19, 100);
        assert!(offer.add_item(BarterSide::VendorList, 20.0, 1));
        assert_eq!(offer.balance(), -20.0);
        assert!(!offer.can_trade(true));
        assert!(!offer.can_trade(false));

        offer.update_caps(20, 100);
        assert!(offer.can_trade(true));
        offer.clear();
        assert_eq!(offer.balance(), 0.0);
        assert!(!offer.can_trade(false));
    }

    #[test]
    fn unordered_nan_balance_is_not_tradeable() {
        let mut offer = BarterOffer::new(100, 100);
        assert!(offer.add_item(BarterSide::PlayerList, f32::NAN, 1));
        assert!(!offer.can_trade(true));
    }
}
