pub const CTDA_SIZE: usize = 28;

pub trait World {
    fn quest_stage(&self, quest_id: u32) -> u8;
    fn quest_var(&self, quest_id: u32, var_index: u32) -> f32;
    fn actor_value(&self, who: u32, av_code: u32) -> f32;
    fn item_count(&self, who: u32, item_id: u32) -> i32;
    fn is_sex(&self, who: u32) -> u8;
    fn in_cell(&self, who: u32, cell_id: u32) -> bool;
    fn is_dead(&self, who: u32) -> bool;
    fn is_in_faction(&self, who: u32, faction_id: u32) -> bool;
    fn random_percent(&self) -> f32;
    fn global_value(&self, _global_id: u32) -> f32 {
        0.0
    }
    fn talked_to_pc(&self, _speaker_id: u32) -> bool {
        false
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

impl CmpOp {
    pub fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Eq),
            1 => Some(Self::Ne),
            2 => Some(Self::Gt),
            3 => Some(Self::Ge),
            4 => Some(Self::Lt),
            5 => Some(Self::Le),
            _ => None,
        }
    }

    pub fn eval_f32(self, lhs: f32, rhs: f32) -> bool {
        if !lhs.is_finite() || !rhs.is_finite() {
            return false;
        }
        match self {
            Self::Eq => (lhs - rhs).abs() <= 1e-5,
            Self::Ne => (lhs - rhs).abs() > 1e-5,
            Self::Gt => lhs > rhs,
            Self::Ge => lhs >= rhs,
            Self::Lt => lhs < rhs,
            Self::Le => lhs <= rhs,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOn {
    Subject = 0,
    Target = 1,
    Reference = 2,
    CombatTarget = 3,
    LinkedRef = 4,
}

impl RunOn {
    pub fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::Subject),
            1 => Some(Self::Target),
            2 => Some(Self::Reference),
            3 => Some(Self::CombatTarget),
            4 => Some(Self::LinkedRef),
            _ => None,
        }
    }
}

/// FNV/FO3 CTDA type/flags byte (byte 0):
/// - bit 0 (0x01): run on target (legacy flag)
/// - bit 1 (0x02): use global (comparison_value bits are a GLOB form_id)
/// - bit 7 (0x80): OR with next/previous in disjunction group
pub const CTDA_FLAG_TARGET: u8 = 0x01;
pub const CTDA_FLAG_USE_GLOBAL: u8 = 0x02;
pub const CTDA_FLAG_OR: u8 = 0x80;

#[derive(Debug, Clone, Copy)]
pub struct CtdaRow {
    pub kind_flags: u8,
    pub comp_raw: u8,
    pub comparison_value: f32,
    pub function_index: u16,
    pub param1: u32,
    pub param2: u32,
    pub run_on: u32,
}

impl CtdaRow {
    pub fn from_bytes(b: &[u8; CTDA_SIZE]) -> Self {
        let kind_flags = b[0];
        let comp_raw = b[1];
        let comparison_value = f32::from_le_bytes([b[4], b[5], b[6], b[7]]);
        let function_index = u16::from_le_bytes([b[8], b[9]]);
        let param1 = u32::from_le_bytes([b[12], b[13], b[14], b[15]]);
        let param2 = u32::from_le_bytes([b[16], b[17], b[18], b[19]]);
        let run_on = u32::from_le_bytes([b[20], b[21], b[22], b[23]]);
        Self {
            kind_flags,
            comp_raw,
            comparison_value,
            function_index,
            param1,
            param2,
            run_on,
        }
    }

    pub fn rhs<W: World + ?Sized>(&self, world: &W) -> f32 {
        if (self.kind_flags & CTDA_FLAG_USE_GLOBAL) != 0 {
            let glob_id = self.comparison_value.to_bits();
            world.global_value(glob_id)
        } else {
            self.comparison_value
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct EvalDiagnostics {
    pub unknown_functions: u32,
    pub unknown_ops: u32,
    pub unknown_run_on: u32,
    pub unknown_flags: u32,
}

fn select_actor(row: &CtdaRow, speaker_id: u32, player_id: u32, target_id: u32) -> Option<u32> {
    if (row.kind_flags & CTDA_FLAG_TARGET) != 0 && row.run_on == 0 {
        return Some(target_id);
    }
    match RunOn::from_code(row.run_on) {
        Some(RunOn::Subject) => Some(speaker_id),
        Some(RunOn::Target) => Some(target_id),
        Some(RunOn::Reference) => Some(if row.param1 != 0 { row.param1 } else { speaker_id }),
        Some(RunOn::CombatTarget) | Some(RunOn::LinkedRef) => Some(player_id),
        None => None,
    }
}

pub fn eval_single<W: World + ?Sized>(
    world: &W,
    row: &CtdaRow,
    speaker_id: u32,
    player_id: u32,
    target_id: u32,
    diag: &mut EvalDiagnostics,
) -> bool {
    let op_code = row.comp_raw >> 5;
    let Some(op) = CmpOp::from_code(op_code) else {
        diag.unknown_ops += 1;
        return false;
    };

    if RunOn::from_code(row.run_on).is_none() {
        diag.unknown_run_on += 1;
        return false;
    }

    let actor = match select_actor(row, speaker_id, player_id, target_id) {
        Some(a) => a,
        None => return false,
    };

    let lhs: f32 = match row.function_index {
        // 14: GetActorValue (param1 = AV code)
        14 => world.actor_value(actor, row.param1),
        // 47: GetItemCount (param1 = item form_id)
        47 => world.item_count(actor, row.param1) as f32,
        // 53: TalkedToPC
        53 => {
            if world.talked_to_pc(speaker_id) {
                1.0
            } else {
                0.0
            }
        }
        // 58: GetStage (param1 = quest form_id)
        58 => world.quest_stage(row.param1) as f32,
        // 70: GetInCell (param1 = cell form_id)
        70 => {
            if world.in_cell(actor, row.param1) {
                1.0
            } else {
                0.0
            }
        }
        // 72: GetIsID (param1 = object/actor form_id)
        72 => {
            if actor == row.param1 {
                1.0
            } else {
                0.0
            }
        }
        // 79: GetQuestVariable (param1 = quest form_id, param2 = var index)
        79 => world.quest_var(row.param1, row.param2),
        // 420: GetIsSex
        420 => world.is_sex(actor) as f32,
        // 421: GetRandomPercent
        421 => world.random_percent(),
        // 431: GetQuestRunning (param1 = quest form_id)
        431 => {
            if world.quest_stage(row.param1) > 0 {
                1.0
            } else {
                0.0
            }
        }
        // 546: GetInFaction (param1 = faction form_id)
        546 => {
            if world.is_in_faction(actor, row.param1) {
                1.0
            } else {
                0.0
            }
        }
        // 427: GetVMScriptVariable (needs VM script variable table)
        427 => {
            diag.unknown_functions += 1;
            return false;
        }
        _ => {
            diag.unknown_functions += 1;
            return false;
        }
    };

    let rhs = row.rhs(world);
    op.eval_f32(lhs, rhs)
}

/// Evaluates CTDA rows where OR binds tighter than AND:
/// Consecutive OR-flagged rows form a disjunction group (`a || b || ...`), and
/// groups are combined with `&&` (`group_1 && group_2 && ...`).
pub fn eval_conditions<W: World + ?Sized>(
    world: &W,
    raw_rows: &[[u8; CTDA_SIZE]],
    speaker_id: u32,
    player_id: u32,
    target_id: u32,
    diag: &mut EvalDiagnostics,
) -> bool {
    if raw_rows.is_empty() {
        return true;
    }

    let mut group_or = false;
    let mut in_or_group = false;

    for raw in raw_rows {
        let row = CtdaRow::from_bytes(raw);
        let is_or = (row.kind_flags & CTDA_FLAG_OR) != 0;
        let known_mask = CTDA_FLAG_OR | CTDA_FLAG_USE_GLOBAL | CTDA_FLAG_TARGET;
        if (row.kind_flags & !known_mask) != 0 {
            diag.unknown_flags += 1;
        }

        let val = eval_single(world, &row, speaker_id, player_id, target_id, diag);

        if is_or {
            group_or = if in_or_group { group_or || val } else { val };
            in_or_group = true;
        } else if in_or_group {
            let group_result = group_or || val;
            group_or = false;
            in_or_group = false;
            if !group_result {
                return false;
            }
        } else if !val {
            return false;
        }
    }

    if in_or_group && !group_or {
        return false;
    }

    true
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestWorld {
        stage: u8,
        glob: f32,
        sex: u8,
        faction: bool,
    }

    impl World for TestWorld {
        fn quest_stage(&self, _quest_id: u32) -> u8 {
            self.stage
        }
        fn quest_var(&self, _quest_id: u32, _var_index: u32) -> f32 {
            0.0
        }
        fn actor_value(&self, _who: u32, _av_code: u32) -> f32 {
            10.0
        }
        fn item_count(&self, _who: u32, _item_id: u32) -> i32 {
            2
        }
        fn is_sex(&self, _who: u32) -> u8 {
            self.sex
        }
        fn in_cell(&self, _who: u32, _cell_id: u32) -> bool {
            true
        }
        fn is_dead(&self, _who: u32) -> bool {
            false
        }
        fn is_in_faction(&self, _who: u32, _faction_id: u32) -> bool {
            self.faction
        }
        fn random_percent(&self) -> f32 {
            25.0
        }
        fn global_value(&self, global_id: u32) -> f32 {
            if global_id == 0x0000_00AA {
                self.glob
            } else {
                0.0
            }
        }
    }

    fn make_ctda(flags: u8, op_code: u8, val_bits: u32, func: u16, p1: u32, run_on: u32) -> [u8; CTDA_SIZE] {
        let mut b = [0u8; CTDA_SIZE];
        b[0] = flags;
        b[1] = op_code << 5;
        b[4..8].copy_from_slice(&val_bits.to_le_bytes());
        b[8..10].copy_from_slice(&func.to_le_bytes());
        b[12..16].copy_from_slice(&p1.to_le_bytes());
        b[20..24].copy_from_slice(&run_on.to_le_bytes());
        b
    }

    #[test]
    fn ctda_global_flag_and_or_precedence() {
        let w = TestWorld {
            stage: 10,
            glob: 10.0,
            sex: 1, // female
            faction: false,
        };
        // (stage == 99 [OR]) || (stage == 10 [AND]) -> true; AND (sex == 0 [OR]) || (sex == 1) -> true
        let rows = [
            make_ctda(CTDA_FLAG_OR, 0, 99.0f32.to_bits(), 58, 0x104C1C, 0),
            make_ctda(0, 0, 10.0f32.to_bits(), 58, 0x104C1C, 0),
            make_ctda(CTDA_FLAG_OR, 0, 0.0f32.to_bits(), 420, 0, 0),
            make_ctda(0, 0, 1.0f32.to_bits(), 420, 0, 0),
            // Global comparison: stage == GLOB(0xAA) -> 10.0 == 10.0
            make_ctda(CTDA_FLAG_USE_GLOBAL, 0, 0x0000_00AA, 58, 0x104C1C, 0),
        ];
        let mut diag = EvalDiagnostics::default();
        assert!(eval_conditions(&w, &rows, 0x104C0C, 0x14, 0x14, &mut diag));
        assert_eq!(diag.unknown_functions, 0);
        assert_eq!(diag.unknown_ops, 0);
    }
}

