//! Pure fast-travel eligibility and elapsed-time helpers.
//!
//! The context is a snapshot of the relevant player, worldspace, cell, script,
//! and destination-marker state. In particular, `script_allows_fast_travel`
//! is the current player state set by `EnableFastTravel`; it is not a quest
//! global. The host currently stores that state in the player's FAST_TRAVEL
//! world effect (including its cell-change persistence flag).
//!
//! The exact native PlayerCharacter time routine and its rounding/quantization
//! are not present in the translated nv-rs sources inspected for this patch.
//! `travel_time_hours` therefore exposes the distance/speed estimate described
//! below, not a claim of bit-for-bit native timing.

/// State needed to decide whether a selected map marker can be fast-travelled to.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FastTravelContext {
    /// Whether the player is currently in combat.
    pub in_combat: bool,
    /// Whether carried weight exceeds carry capacity.
    pub overencumbered: bool,
    /// The New Vegas Long Haul perk bypasses the overencumbrance restriction.
    pub has_long_haul_perk: bool,
    /// Whether the current WRLD permits fast travel.
    pub worldspace_allows_fast_travel: bool,
    /// Whether the current CELL permits fast travel.
    pub cell_allows_fast_travel: bool,
    /// Current player-scoped state established by `EnableFastTravel`.
    pub script_allows_fast_travel: bool,
    /// Whether the destination marker is visible/discovered by the player.
    pub marker_discovered: bool,
    /// Whether the destination marker's `Can Travel To` data flag is set.
    pub marker_can_travel_to: bool,
    /// Whether the player is currently in an interior cell.
    pub in_interior: bool,
    /// Whether the player is in sneak mode when starting fast travel.
    pub player_is_sneaking: bool,
    /// Current `fFastTravelSpeedMult` game setting.
    pub fast_travel_speed_mult: f32,
}

/// The first fast-travel eligibility failure returned by [`can_fast_travel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FastTravelRefusal {
    MarkerUndiscovered,
    MarkerCannotTravelTo,
    InCombat,
    Overencumbered,
    InteriorCell,
    WorldspaceDisallowsFastTravel,
    CellDisallowsFastTravel,
    ScriptDisabled,
}

impl FastTravelRefusal {
    /// Name of the executable's GMST string shown for this refusal.
    ///
    /// Interior, CELL, and WRLD restrictions all use `sNoFastTravelCell`.
    /// A marker without `Can Travel To` is rejected by the map-menu marker
    /// gate; the engine's undiscovered-marker message is the closest exposed
    /// refusal string for that gate.
    pub const fn message_gmst(self) -> &'static str {
        match self {
            Self::MarkerUndiscovered | Self::MarkerCannotTravelTo => {
                "sNoFastTravelUndiscovered"
            }
            Self::InCombat => "sNoFastTravelCombat",
            Self::Overencumbered => "sNoFastTravelOverencumbered",
            Self::InteriorCell
            | Self::WorldspaceDisallowsFastTravel
            | Self::CellDisallowsFastTravel => "sNoFastTravelCell",
            Self::ScriptDisabled => "sNoFastTravelScriptBlock",
        }
    }
}

/// Return whether the current player may travel to the selected marker.
///
/// Check order is deterministic for callers that provide more than one
/// failing condition. The native executable's complete cross-condition
/// message precedence was not recovered, so this order is not asserted to be
/// the original order.
pub fn can_fast_travel(ctx: &FastTravelContext) -> Result<(), FastTravelRefusal> {
    if !ctx.marker_discovered {
        return Err(FastTravelRefusal::MarkerUndiscovered);
    }
    if !ctx.marker_can_travel_to {
        return Err(FastTravelRefusal::MarkerCannotTravelTo);
    }
    if ctx.in_combat {
        return Err(FastTravelRefusal::InCombat);
    }
    if ctx.overencumbered && !ctx.has_long_haul_perk {
        return Err(FastTravelRefusal::Overencumbered);
    }
    if ctx.in_interior {
        return Err(FastTravelRefusal::InteriorCell);
    }
    if !ctx.worldspace_allows_fast_travel {
        return Err(FastTravelRefusal::WorldspaceDisallowsFastTravel);
    }
    if !ctx.cell_allows_fast_travel {
        return Err(FastTravelRefusal::CellDisallowsFastTravel);
    }
    if !ctx.script_allows_fast_travel {
        return Err(FastTravelRefusal::ScriptDisabled);
    }
    Ok(())
}

/// Estimate elapsed game hours for a straight-line trip between two positions.
///
/// This uses the Bethesda distance/speed estimate:
/// `((distance / 10) / fFastTravelSpeedMult) / 60 / 24`.
/// New Vegas doubles the resulting time when the player starts the trip while
/// sneaking. Native rounding to the game's observed ten-minute/hour increments
/// is intentionally not fabricated here; exact PlayerCharacter behavior is
/// still MISSING from the translated source.
pub fn travel_time_hours(
    from: [f32; 3],
    to: [f32; 3],
    ctx: &FastTravelContext,
) -> f32 {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let dz = to[2] - from[2];
    let distance = (dx * dx + dy * dy + dz * dz).sqrt();
    let mut hours = (((distance / 10.0) / ctx.fast_travel_speed_mult) / 60.0) / 24.0;
    if ctx.player_is_sneaking {
        hours *= 2.0;
    }
    hours
}

#[cfg(test)]
mod tests {
    use super::{can_fast_travel, travel_time_hours, FastTravelContext, FastTravelRefusal};

    fn context() -> FastTravelContext {
        FastTravelContext {
            in_combat: false,
            overencumbered: false,
            has_long_haul_perk: false,
            worldspace_allows_fast_travel: true,
            cell_allows_fast_travel: true,
            script_allows_fast_travel: true,
            marker_discovered: true,
            marker_can_travel_to: true,
            in_interior: false,
            player_is_sneaking: false,
            fast_travel_speed_mult: 1.0,
        }
    }

    #[test]
    fn discovered_marker_is_required() {
        let mut ctx = context();
        ctx.marker_discovered = false;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::MarkerUndiscovered);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelUndiscovered");
    }

    #[test]
    fn marker_can_travel_to_flag_is_required() {
        let mut ctx = context();
        ctx.marker_can_travel_to = false;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::MarkerCannotTravelTo);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelUndiscovered");
    }

    #[test]
    fn combat_refuses_fast_travel() {
        let mut ctx = context();
        ctx.in_combat = true;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::InCombat);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelCombat");
    }

    #[test]
    fn overencumbrance_refuses_without_long_haul() {
        let mut ctx = context();
        ctx.overencumbered = true;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::Overencumbered);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelOverencumbered");
    }

    #[test]
    fn long_haul_allows_fast_travel_while_overencumbered() {
        let mut ctx = context();
        ctx.overencumbered = true;
        ctx.has_long_haul_perk = true;
        assert_eq!(can_fast_travel(&ctx), Ok(()));
    }

    #[test]
    fn interior_cell_refuses_with_cell_message() {
        let mut ctx = context();
        ctx.in_interior = true;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::InteriorCell);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelCell");
    }

    #[test]
    fn worldspace_flag_refuses_with_cell_message() {
        let mut ctx = context();
        ctx.worldspace_allows_fast_travel = false;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::WorldspaceDisallowsFastTravel);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelCell");
    }

    #[test]
    fn cell_flag_refuses_with_cell_message() {
        let mut ctx = context();
        ctx.cell_allows_fast_travel = false;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::CellDisallowsFastTravel);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelCell");
    }

    #[test]
    fn enable_fast_travel_script_block_refuses() {
        let mut ctx = context();
        ctx.script_allows_fast_travel = false;
        let refusal = can_fast_travel(&ctx).unwrap_err();
        assert_eq!(refusal, FastTravelRefusal::ScriptDisabled);
        assert_eq!(refusal.message_gmst(), "sNoFastTravelScriptBlock");
    }

    #[test]
    fn travel_time_uses_speed_multiplier_and_sneak_modifier() {
        let mut ctx = context();
        let normal = travel_time_hours([0.0, 0.0, 0.0], [1000.0, 0.0, 0.0], &ctx);
        assert!((normal - (1000.0 / 10.0 / 60.0 / 24.0)).abs() < 0.000001);

        ctx.fast_travel_speed_mult = 2.0;
        let faster = travel_time_hours([0.0, 0.0, 0.0], [1000.0, 0.0, 0.0], &ctx);
        assert!((faster - normal / 2.0).abs() < 0.000001);

        ctx.player_is_sneaking = true;
        let sneaking = travel_time_hours([0.0, 0.0, 0.0], [1000.0, 0.0, 0.0], &ctx);
        assert!((sneaking - faster * 2.0).abs() < 0.000001);
    }
}
