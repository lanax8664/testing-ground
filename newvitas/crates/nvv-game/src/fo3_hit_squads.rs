/// Models the Regulators control script's one-time OnLoad spawn gate.
/// Source: UESP, "Fallout 3:Regulators"; GECK wiki (GetDistance/OnLoad scripting).
pub struct Squad {
    pub done_once: bool,
}

/// Returns true when the original Regulators OnLoad conditions enable its parent.
/// Source: UESP, "Fallout 3:Regulators"; GECK wiki (GetAV, GetLevel, HasPerk, GetDistance).
pub fn regulators_should_spawn(
    s: &mut Squad,
    karma: i32,
    level: u32,
    has_lawbringer: bool,
    dist: f32,
) -> bool {
    // CHOICE: the script's integer KarmaEvil global is -250; compare inclusively as written.
    if !s.done_once && karma <= -250 && level >= 6 && !has_lawbringer && dist <= 4000.0 {
        s.done_once = true;
        true
    } else {
        false
    }
}

/// Returns true when the original Talon Company OnLoad conditions enable its parent.
/// Source: UESP, "Fallout 3:Talon Company"; GECK wiki (GetAV, GetLevel, HasPerk, GetDistance).
pub fn talon_should_spawn(
    s: &mut Squad,
    karma: i32,
    level: u32,
    has_contract_killer: bool,
    dist: f32,
) -> bool {
    // CHOICE: the script's integer KarmaGood global is 250; compare inclusively as written.
    if !s.done_once && karma >= 250 && level >= 6 && !has_contract_killer && dist <= 4000.0 {
        s.done_once = true;
        true
    } else {
        false
    }
}

/// Maps karma to the squad faction threshold specified by the Fallout 3 karma globals.
/// Source: UESP, "Fallout 3:Regulators" and "Fallout 3:Talon Company"; GECK wiki (global variables).
pub fn squad_for_karma(karma: i32) -> Option<&'static str> {
    if karma <= -250 {
        Some("RegulatorFaction")
    } else if karma >= 250 {
        Some("TalonCompany")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn evil_spawns_regulators_once() {
        let mut s = Squad { done_once: false };
        assert!(regulators_should_spawn(&mut s, -300, 6, false, 3000.0));
        assert!(!regulators_should_spawn(&mut s, -300, 6, false, 3000.0));
    }

    #[test]
    fn contract_killer_blocks_talon() {
        let mut s = Squad { done_once: false };
        assert!(!talon_should_spawn(&mut s, 300, 10, true, 100.0));
    }

    #[test]
    fn neutral_karma_spawns_neither() {
        // Hand calculation: 0 > -250 and 0 < 250, so neither inclusive karma gate passes.
        let mut regulators = Squad { done_once: false };
        let mut talon = Squad { done_once: false };
        assert!(!regulators_should_spawn(&mut regulators, 0, 10, false, 100.0));
        assert!(!talon_should_spawn(&mut talon, 0, 10, false, 100.0));
        assert_eq!(squad_for_karma(0), None);
    }
}
