//! Renderer-free Pip-Boy DATA / Quests page driver.
//!
//! The DATA screen is part of MapMenu, so the menu XML target is
//! `menus\\main\\map_menu.xml` (not a standalone `quests_menu.xml`). The XML
//! owns layout, row art, fonts and the completed/active styling formulas.
//! This driver supplies quest/objective text, list ordering, selection, and
//! boolean row-state traits. Exact XML paths, template names and trait names
//! are inputs because they could not be verified against the owner's game XML.
//!
//! Behaviour established from the Fallout: New Vegas manual:
//! - unfinished quests are bright; completed or failed quests are dim;
//! - the current active quest has a small box marker;
//! - displayed, incomplete objectives precede displayed, completed objectives.
//!
//! Objective index is retained as data. The GECK says an objective index is an
//! identifier and has no special ordering meaning, so this driver preserves
//! the supplied objective-slice order within each completion group rather than
//! inventing a numeric sort. The caller must pass quests in the engine's source
//! order and objectives in the engine's objective-array order.

use crate::inventory_driver::{
    create_list_rows, update_list_rows, ListRowData, ListRows,
};
use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

/// The Pip-Boy DATA page (including Quests) is hosted by MapMenu.
pub const QUESTS_MENU_XML: &str = "menus\\main\\map_menu.xml";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QuestFlags {
    pub completed: bool,
    pub failed: bool,
}

impl QuestFlags {
    pub const fn is_finished(self) -> bool {
        self.completed || self.failed
    }
}

/// One objective from the quest's objective array.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestObjective<'a> {
    pub index: u32,
    pub text: &'a str,
    /// `GetObjectiveDisplayed`: whether this objective is present in the Pip-Boy.
    pub displayed: bool,
    /// `GetObjectiveCompleted`: completed objectives remain displayed but move
    /// below incomplete objectives and use the XML's completed styling.
    pub completed: bool,
}

/// One quest already admitted to the player's Pip-Boy quest list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QuestData<'a> {
    pub id: u32,
    pub name: &'a str,
    pub flags: QuestFlags,
    pub objectives: &'a [QuestObjective<'a>],
}

/// The game-owned values used to refresh the page.
#[derive(Debug, Clone, Copy)]
pub struct QuestsInputs<'a> {
    pub quests: &'a [QuestData<'a>],
    /// `GetActiveQuest`; this is the one quest with the small active marker.
    pub active_quest_id: Option<u32>,
    /// The quest highlighted in the left-hand list.
    pub selected_quest_id: Option<u32>,
}

/// XML bindings discovered from the actual MapMenu file by the caller.
///
/// `*_completed_trait` is the row-root trait consumed by that XML template's
/// own style formulas (for example one of its `userN` values). It is purposely
/// not hard-coded here: the native trait name/value contract was not found.
/// `active_marker_tile_name` is the exact child tile name for the small active
/// quest box, not the list-selection highlight.
#[derive(Debug, Clone, Copy)]
pub struct QuestMenuLayout<'a> {
    pub quest_list_path: &'a str,
    pub quest_row_template: &'a str,
    pub objective_list_path: &'a str,
    pub objective_row_template: &'a str,
    pub quest_row_capacity: usize,
    pub objective_row_capacity: usize,
    pub quest_completed_trait: Option<&'a str>,
    pub objective_completed_trait: Option<&'a str>,
    pub active_marker_tile_name: Option<&'a str>,
}

#[derive(Debug, Clone)]
pub struct QuestsMenuBindings {
    quest_rows: ListRows,
    objective_rows: ListRows,
    quest_completed_trait: Option<String>,
    objective_completed_trait: Option<String>,
    active_marker_tile_name: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveQuestCommand {
    None,
    SetActiveQuest(u32),
    ClearActiveQuest,
}

/// Original list ordering: unfinished quests first, then completed or failed.
/// The order within each group is the caller's source order.
pub fn ordered_quest_indices(quests: &[QuestData<'_>]) -> Vec<usize> {
    let mut result = Vec::with_capacity(quests.len());
    for finished in [false, true] {
        for (index, quest) in quests.iter().enumerate() {
            if quest.flags.is_finished() == finished {
                result.push(index);
            }
        }
    }
    result
}

/// Only displayed objectives are listed. Incomplete objectives come first;
/// completed objectives follow, preserving source order within each group.
pub fn ordered_displayed_objective_indices(
    objectives: &[QuestObjective<'_>],
) -> Vec<usize> {
    let mut result = Vec::with_capacity(objectives.len());
    for completed in [false, true] {
        for (index, objective) in objectives.iter().enumerate() {
            if objective.displayed && objective.completed == completed {
                result.push(index);
            }
        }
    }
    result
}

/// Toggle the currently selected quest. Finished/failed quests cannot become
/// active. The caller performs the returned game action so this driver stays
/// renderer-free and does not mutate game state.
pub fn active_quest_command(inputs: &QuestsInputs<'_>) -> ActiveQuestCommand {
    let Some(selected_id) = inputs.selected_quest_id else {
        return ActiveQuestCommand::None;
    };
    let Some(quest) = inputs.quests.iter().find(|quest| quest.id == selected_id) else {
        return ActiveQuestCommand::None;
    };
    if quest.flags.is_finished() {
        ActiveQuestCommand::None
    } else if inputs.active_quest_id == Some(selected_id) {
        ActiveQuestCommand::ClearActiveQuest
    } else {
        ActiveQuestCommand::SetActiveQuest(selected_id)
    }
}

/// Instantiate the two XML-owned row templates once, then populate the page.
pub fn create_quests_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    layout: &QuestMenuLayout<'_>,
    inputs: &QuestsInputs<'_>,
) -> Result<(QuestsMenuBindings, Vec<String>), String> {
    let (quest_rows, mut warnings) = create_list_rows(
        menu,
        layout.quest_list_path,
        layout.quest_row_template,
        layout.quest_row_capacity,
        environment,
    )?;
    let (objective_rows, objective_warnings) = create_list_rows(
        menu,
        layout.objective_list_path,
        layout.objective_row_template,
        layout.objective_row_capacity,
        environment,
    )?;
    warnings.extend(objective_warnings);

    if layout.quest_completed_trait.is_none() {
        warnings.push(
            "quest rows: no completed-state XML trait configured; completion ordering is applied, but the XML styling flag is not written".to_owned(),
        );
    }
    if layout.objective_completed_trait.is_none() {
        warnings.push(
            "objective rows: no completed-state XML trait configured; completion ordering is applied, but the XML styling flag is not written".to_owned(),
        );
    }
    if layout.active_marker_tile_name.is_none() {
        warnings.push(
            "quest rows: no active-marker child tile name configured; active marker is not written".to_owned(),
        );
    }

    let bindings = QuestsMenuBindings {
        quest_rows,
        objective_rows,
        quest_completed_trait: layout.quest_completed_trait.map(str::to_owned),
        objective_completed_trait: layout.objective_completed_trait.map(str::to_owned),
        active_marker_tile_name: layout.active_marker_tile_name.map(str::to_owned),
    };
    update_quests_menu(menu, environment, &bindings, inputs);
    Ok((bindings, warnings))
}

/// Refresh the left quest list and the selected quest's objective list.
pub fn update_quests_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    bindings: &QuestsMenuBindings,
    inputs: &QuestsInputs<'_>,
) {
    let quest_order = ordered_quest_indices(inputs.quests);
    let quest_entries: Vec<ListRowData<'_>> = quest_order
        .iter()
        .map(|&index| ListRowData {
            name: inputs.quests[index].name,
            count: 1,
        })
        .collect();
    let selected_row = inputs.selected_quest_id.and_then(|id| {
        quest_order
            .iter()
            .position(|&index| inputs.quests[index].id == id)
    });
    update_list_rows(menu, &bindings.quest_rows, &quest_entries, selected_row);

    apply_quest_row_state(menu, environment, bindings, inputs, &quest_order);

    let selected_quest = inputs
        .selected_quest_id
        .and_then(|id| inputs.quests.iter().find(|quest| quest.id == id));
    let objective_order = selected_quest
        .map(|quest| ordered_displayed_objective_indices(quest.objectives))
        .unwrap_or_default();
    let objective_entries: Vec<ListRowData<'_>> = selected_quest
        .map(|quest| {
            objective_order
                .iter()
                .map(|&index| ListRowData {
                    name: quest.objectives[index].text,
                    count: 1,
                })
                .collect()
        })
        .unwrap_or_default();
    update_list_rows(menu, &bindings.objective_rows, &objective_entries, None);

    if let (Some(quest), Some(trait_name)) =
        (selected_quest, bindings.objective_completed_trait.as_deref())
    {
        apply_objective_row_state(
            menu,
            environment,
            &bindings.objective_rows,
            quest,
            &objective_order,
            trait_name,
        );
    }
}

fn apply_quest_row_state(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    bindings: &QuestsMenuBindings,
    inputs: &QuestsInputs<'_>,
    ordered: &[usize],
) {
    if bindings.quest_completed_trait.is_none() && bindings.active_marker_tile_name.is_none() {
        return;
    }
    let evaluated = menu.evaluate(environment).to_vec();
    for (slot, row) in bindings.quest_rows.iter().enumerate() {
        let data_index = row_data_index(&evaluated, row.root, slot);
        let Some(&quest_index) = ordered.get(data_index) else {
            continue;
        };
        let quest = &inputs.quests[quest_index];
        if let Some(trait_name) = bindings.quest_completed_trait.as_deref() {
            menu.set_trait_index(
                row.root,
                trait_name,
                MenuValue::Number(if quest.flags.is_finished() { 1.0 } else { 0.0 }),
            );
        }
        if let Some(marker_name) = bindings.active_marker_tile_name.as_deref() {
            if let Some(marker) = find_named_descendant(&evaluated, row.root, marker_name) {
                menu.set_trait_index(
                    marker,
                    "visible",
                    MenuValue::Number(if inputs.active_quest_id == Some(quest.id) {
                        1.0
                    } else {
                        0.0
                    }),
                );
            }
        }
    }
}

fn apply_objective_row_state(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    rows: &ListRows,
    quest: &QuestData<'_>,
    ordered: &[usize],
    completed_trait: &str,
) {
    let evaluated = menu.evaluate(environment).to_vec();
    for (slot, row) in rows.iter().enumerate() {
        let data_index = row_data_index(&evaluated, row.root, slot);
        let Some(&objective_index) = ordered.get(data_index) else {
            continue;
        };
        let objective = &quest.objectives[objective_index];
        menu.set_trait_index(
            row.root,
            completed_trait,
            MenuValue::Number(if objective.completed { 1.0 } else { 0.0 }),
        );
    }
}

/// `update_list_rows` writes each reused row's `_y = entry_index * height`.
/// Recovering the data index from those traits lets state flags follow scrolling
/// without duplicating ListBox's scroll-step calculation here.
fn row_data_index(tiles: &[crate::menu_eval::EvaluatedTile], root: usize, fallback: usize) -> usize {
    let Some(tile) = tiles.get(root) else {
        return fallback;
    };
    let y = tile.traits.get("_y").and_then(MenuValue::as_number);
    let height = tile
        .traits
        .get("height")
        .and_then(MenuValue::as_number)
        .or_else(|| tile.height.as_ref().and_then(MenuValue::as_number));
    match (y, height) {
        (Some(y), Some(height)) if height > 0.0 => (y / height).round().max(0.0) as usize,
        _ => fallback,
    }
}

fn find_named_descendant(
    tiles: &[crate::menu_eval::EvaluatedTile],
    root: usize,
    name: &str,
) -> Option<usize> {
    tiles.iter().enumerate().find_map(|(index, tile)| {
        if index == root
            || !tile
                .name
                .as_deref()
                .map_or(false, |candidate| candidate.eq_ignore_ascii_case(name))
        {
            return None;
        }
        let mut parent = tile.parent_index;
        let mut remaining = tiles.len();
        while let Some(parent_index) = parent {
            if parent_index == root {
                return Some(index);
            }
            if remaining == 0 {
                break;
            }
            remaining -= 1;
            parent = tiles.get(parent_index).and_then(|ancestor| ancestor.parent_index);
        }
        None
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic fixture only: no ESM/ESP or installed game files are read.
    static OBJECTIVES: [QuestObjective<'static>; 4] = [
        QuestObjective { index: 10, text: "Find the key", displayed: true, completed: false },
        QuestObjective { index: 20, text: "Open the gate", displayed: true, completed: true },
        QuestObjective { index: 30, text: "Speak to the guard", displayed: false, completed: false },
        QuestObjective { index: 40, text: "Leave the vault", displayed: true, completed: false },
    ];

    fn fixture() -> [QuestData<'static>; 4] {
        let quests = [
            QuestData {
                id: 0x100,
                name: "Active B",
                flags: QuestFlags::default(),
                objectives: &OBJECTIVES,
            },
            QuestData {
                id: 0x200,
                name: "Completed A",
                flags: QuestFlags { completed: true, failed: false },
                objectives: &[],
            },
            QuestData {
                id: 0x300,
                name: "Failed A",
                flags: QuestFlags { completed: false, failed: true },
                objectives: &[],
            },
            QuestData {
                id: 0x400,
                name: "Active A",
                flags: QuestFlags::default(),
                objectives: &[],
            },
        ];
        quests
    }

    #[test]
    fn quest_fixture_groups_unfinished_before_completed_and_failed_stably() {
        let quests = fixture();
        assert_eq!(ordered_quest_indices(&quests), vec![0, 3, 1, 2]);
    }

    #[test]
    fn objective_fixture_filters_hidden_and_puts_completed_last() {
        assert_eq!(ordered_displayed_objective_indices(&OBJECTIVES), vec![0, 3, 1]);
    }

    #[test]
    fn active_quest_fixture_toggles_and_rejects_finished_entries() {
        let quests = fixture();
        let selected = QuestsInputs {
            quests: &quests,
            active_quest_id: Some(0x100),
            selected_quest_id: Some(0x100),
        };
        assert_eq!(active_quest_command(&selected), ActiveQuestCommand::ClearActiveQuest);

        let selected_other = QuestsInputs {
            active_quest_id: Some(0x100),
            selected_quest_id: Some(0x400),
            ..selected
        };
        assert_eq!(active_quest_command(&selected_other), ActiveQuestCommand::SetActiveQuest(0x400));

        let selected_finished = QuestsInputs {
            selected_quest_id: Some(0x200),
            ..selected
        };
        assert_eq!(active_quest_command(&selected_finished), ActiveQuestCommand::None);
    }
}
