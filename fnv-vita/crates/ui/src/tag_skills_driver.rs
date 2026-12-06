//! Renderer-free CharGenMenu tag-skill driver.
//!
//! The retail menu enumerates actor-value section 2, skips entries with flag
//! 0x2000, and sorts the remainder with CompareActorValueNames. The UI crate
//! does not own that executable table or comparator, so the host supplies the
//! resulting thirteen definitions in native order, with names from the game's
//! actor-value data. No skill names or localized strings are baked here.
//!
//! `TagSkillsBindings::create` finds CharGenMenu tile id 1 and clones the row
//! template once per supplied skill. The host supplies the live tag GMST and
//! opening class-tag state; this module does not mutate SPECIAL/base AVs.
//!
//! The behavior is implemented by `CharGenMenu`, not the separate LevelUpMenu
//! class. The decomp shows an opaque template token (`DAT_01071ca0`); the
//! readable `CGM_SelectItemTemplate` name follows nv-rs and remains an XML
//! integration check.
use crate::hud_driver::HudTileWriter;
use crate::inventory_driver::{ListRowData, ListRows};
use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

pub const TAG_SKILL_COUNT: usize = 13;
/// Normal new-character opening configuration; native caller supplies aiMaxPoints.
pub const DEFAULT_TAG_LIMIT: usize = 3;
/// Four class tag slots are available to the native close routine.
pub const MAX_TAG_SLOTS: usize = 4;
/// GECK's vanilla default for fAVDTagSkillBonus; callers should pass the live GMST.
pub const DEFAULT_TAG_BONUS: f64 = 15.0;
/// CharGenMenu::InitSkillList uses m_pTiles[1] as its ListBox parent.
pub const SKILL_LIST_CONTAINER_ID: i32 = 1;
/// Template token passed to the native SkillList::Initialize path (nv-rs name).
pub const SKILL_ROW_TEMPLATE: &str = "CGM_SelectItemTemplate";
/// Native CharGenMenu option IDs used by the tag-skill list and close tile.
pub const SKILL_ROW_OPTION_ID: u32 = 9;
pub const CLOSE_OPTION_ID: u32 = 6;
/// CharGenMenu::HandleButton routes gamepad button 11 through close tile 6.
pub const GAMEPAD_BACK_BUTTON: u32 = 11;

/// One row from the game's actor-value table. Supply exactly thirteen entries,
/// already filtered and sorted like CharGenMenu::InitSkillList; `name` must be
/// the source/localized actor-value display name, not a translated guess.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TagSkillDefinition<'a> {
    pub actor_value: u16,
    pub name: &'a str,
}

pub type TagSkillCatalog<'a> = [TagSkillDefinition<'a>; TAG_SKILL_COUNT];

fn catalog_actor_values(catalog: &TagSkillCatalog<'_>) -> [u16; TAG_SKILL_COUNT] {
    std::array::from_fn(|index| catalog[index].actor_value)
}

fn validate_catalog(catalog: &TagSkillCatalog<'_>) -> Result<(), String> {
    for (index, skill) in catalog.iter().enumerate() {
        if skill.name.trim().is_empty() {
            return Err(format!("tag skill {index} has an empty actor-value name"));
        }
        if catalog[..index]
            .iter()
            .any(|previous| previous.actor_value == skill.actor_value)
        {
            return Err(format!("duplicate tag-skill actor value {}", skill.actor_value));
        }
    }
    Ok(())
}

fn skill_index(actor_values: &[u16; TAG_SKILL_COUNT], actor_value: u16) -> Option<usize> {
    actor_values.iter().position(|candidate| *candidate == actor_value)
}

/// Tile bindings for rows cloned from the menu-owned CGM template.
/// The order and labels are borrowed from the host's actor-value table.
#[derive(Debug, Clone)]
pub struct TagSkillsBindings<'a> {
    rows: [usize; TAG_SKILL_COUNT],
    actor_values: [u16; TAG_SKILL_COUNT],
    names: [&'a str; TAG_SKILL_COUNT],
    list_rows: ListRows,
}

impl<'a> TagSkillsBindings<'a> {
    /// Find CharGenMenu's slot-1 list tile and instantiate thirteen native rows.
    /// The caller must provide the actor-value section 2 results in native
    /// CompareActorValueNames order, excluding flag-0x2000 entries.
    pub fn create(
        menu: &mut MenuInstance,
        environment: &dyn MenuEnvironment,
        catalog: &TagSkillCatalog<'a>,
    ) -> Result<(Self, Vec<String>), String> {
        validate_catalog(catalog)?;
        let evaluated = menu.evaluate(environment).to_vec();
        let list_path = evaluated
            .iter()
            .find(|tile| {
                tile.traits
                    .get("id")
                    .and_then(MenuValue::as_number)
                    == Some(f64::from(SKILL_LIST_CONTAINER_ID))
            })
            .map(|tile| tile.path.clone())
            .ok_or_else(|| {
                format!(
                    "CharGenMenu list container (tile id {}) not found",
                    SKILL_LIST_CONTAINER_ID,
                )
            })?;

        let row_data: [ListRowData<'_>; TAG_SKILL_COUNT] =
            std::array::from_fn(|index| ListRowData {
                name: catalog[index].name,
                count: 1,
            });
        let (list_rows, warnings) = crate::inventory_driver::create_list_rows(
            menu,
            &list_path,
            SKILL_ROW_TEMPLATE,
            TAG_SKILL_COUNT,
            environment,
        )?;
        if list_rows.row_roots.len() != TAG_SKILL_COUNT {
            return Err(format!(
                "tag-skill row builder returned {} rows; expected {}",
                list_rows.row_roots.len(),
                TAG_SKILL_COUNT,
            ));
        }
        let mut rows = [0; TAG_SKILL_COUNT];
        rows.copy_from_slice(&list_rows.row_roots);

        crate::inventory_driver::update_list_rows(menu, &list_rows, &row_data, None);

        for row in rows.iter().copied() {
            if !menu.set_trait_index(
                row,
                "id",
                MenuValue::Number(SKILL_ROW_OPTION_ID as f64),
            ) {
                return Err(format!("could not set skill-row option ID on tile {row}"));
            }
            if !menu.set_trait_index(row, "_selected", MenuValue::Number(0.0)) {
                return Err(format!("could not initialize tag selection on tile {row}"));
            }
        }

        Ok((
            Self {
                rows,
                actor_values: catalog_actor_values(catalog),
                names: std::array::from_fn(|index| catalog[index].name),
                list_rows,
            },
            warnings,
        ))
    }

    /// Return the menu tile associated with an actor-value code.
    pub fn tile_index(&self, actor_value: u16) -> Option<usize> {
        skill_index(&self.actor_values, actor_value).map(|index| self.rows[index])
    }

    /// Resolve a clicked row root back to the actor value it represents.
    pub fn actor_value_for_tile(&self, tile_index: usize) -> Option<u16> {
        self.rows
            .iter()
            .position(|root| *root == tile_index)
            .map(|index| self.actor_values[index])
    }

    pub fn rows(&self) -> &[usize; TAG_SKILL_COUNT] {
        &self.rows
    }

    /// Update the independent ListBox highlight/scroll position. `None` clears
    /// the highlight; tag selection remains controlled by `_selected`.
    pub fn update_highlight(
        &self,
        menu: &mut dyn HudTileWriter,
        highlighted_row: Option<usize>,
    ) -> usize {
        let row_data: [ListRowData<'_>; TAG_SKILL_COUNT] =
            std::array::from_fn(|index| ListRowData {
                name: self.names[index],
                count: 1,
            });
        crate::inventory_driver::update_list_rows(
            menu,
            &self.list_rows,
            &row_data,
            highlighted_row,
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagSkillsCloseReason {
    /// Native click option id 6.
    Confirm,
    /// Native gamepad button 11 is routed through option id 6 when its tile is active.
    Back,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TagSkillsCommit {
    /// The exact ordered catalog used by this menu instance.
    pub actor_values: [u16; TAG_SKILL_COUNT],
    /// Selected actor-value indices in the native ListBox traversal order.
    pub tagged: [u16; MAX_TAG_SLOTS],
    pub tagged_count: usize,
    /// Per-skill changes to the tag-derived AV component, in catalog order.
    /// Positive adds a tag bonus; negative removes one.
    pub av_deltas: [f64; TAG_SKILL_COUNT],
}

impl TagSkillsCommit {
    pub fn tagged_at(&self, slot: usize) -> Option<u16> {
        if slot < self.tagged_count {
            Some(self.tagged[slot])
        } else {
            None
        }
    }

    pub fn av_delta(&self, actor_value: u16) -> Option<f64> {
        skill_index(&self.actor_values, actor_value).map(|index| self.av_deltas[index])
    }

    /// Apply returned deltas to a cached/current AV view already containing
    /// opening tag bonuses. Values must be in the same order as actor_values.
    /// Vanilla writes the player's class tag slots; the engine's derived-AV
    /// calculation supplies the additive component, not a SPECIAL mutation.
    pub fn apply_cached_av_deltas(&self, skill_values: &mut [f64; TAG_SKILL_COUNT]) {
        for (value, delta) in skill_values.iter_mut().zip(self.av_deltas.iter()) {
            *value += *delta;
        }
    }
}

/**
 * Row events report the resulting net AV-component delta relative to the
 * opening class tags. In particular, reselecting a previously tagged skill
 * that was initially hidden reports zero, not a second +15 bonus.
 */
#[derive(Debug, Clone, PartialEq)]
pub enum TagSkillsEvent {
    Picked { actor_value: u16, av_delta: f64 },
    Unpicked { actor_value: u16, av_delta: f64 },
    LimitReached,
    Locked,
    UnknownSkill,
    Closed {
        reason: TagSkillsCloseReason,
        commit: TagSkillsCommit,
    },
    Ignored,
}

/// Tag-selection state. `opening_tagged` records the class tags present before
/// the menu opens; `selected` is the state that will be written on close.
/// `points_used` mirrors CharGenMenu's counter, which is not always identical
/// to selected_count in edit/only-add modes.
#[derive(Debug, Clone, PartialEq)]
pub struct TagSkillsDriver {
    actor_values: [u16; TAG_SKILL_COUNT],
    opening_tagged: [bool; TAG_SKILL_COUNT],
    selected: [bool; TAG_SKILL_COUNT],
    locked: [bool; TAG_SKILL_COUNT],
    max_points: i32,
    points_used: i32,
    tag_bonus: f64,
    closed: bool,
}

impl TagSkillsDriver {
    /// New-character tag sheet: no opening tags, three points, vanilla +15 GMST.
    pub fn new(catalog: &TagSkillCatalog<'_>) -> Result<Self, String> {
        Self::with_options(catalog, &[], &[], false, DEFAULT_TAG_LIMIT as i32, 0, DEFAULT_TAG_BONUS)
    }

    /// Construct a sheet for native CharGenMenu variants.
    /// `initial_tagged` are class tags present before the menu opens.
    /// `show_initial_tagged` controls their initial `_selected` state.
    /// `locked_tagged` identifies existing class tags protected by `onlyAddValues`;
    /// a hidden old tag may be selected once, but then cannot be removed.
    /// `max_points` and `points_used_at_open` are the native menu's
    /// `m_iPointsRemaining` and `m_iPointsUsed` inputs; pass the caller's values.
    pub fn with_options(
        catalog: &TagSkillCatalog<'_>,
        initial_tagged: &[u16],
        locked_tagged: &[u16],
        show_initial_tagged: bool,
        max_points: i32,
        points_used_at_open: i32,
        tag_bonus: f64,
    ) -> Result<Self, String> {
        validate_catalog(catalog)?;
        if max_points <= 0 || max_points > MAX_TAG_SLOTS as i32 {
            return Err(format!(
                "tag point limit must be in 1..={MAX_TAG_SLOTS}, got {max_points}"
            ));
        }
        if initial_tagged.len() > MAX_TAG_SLOTS {
            return Err(format!(
                "at most {MAX_TAG_SLOTS} opening class tag skills are supported"
            ));
        }
        if !tag_bonus.is_finite() {
            return Err("tag bonus must be finite".to_owned());
        }

        let actor_values = catalog_actor_values(catalog);
        let mut opening_tagged = [false; TAG_SKILL_COUNT];
        for actor_value in initial_tagged.iter().copied() {
            let index = skill_index(&actor_values, actor_value)
                .ok_or_else(|| format!("actor value {actor_value} is not in the tag catalog"))?;
            if opening_tagged[index] {
                return Err(format!("duplicate opening tag skill {actor_value}"));
            }
            opening_tagged[index] = true;
        }
        let selected = if show_initial_tagged {
            opening_tagged
        } else {
            [false; TAG_SKILL_COUNT]
        };
        let mut locked = [false; TAG_SKILL_COUNT];
        for actor_value in locked_tagged.iter().copied() {
            let index = skill_index(&actor_values, actor_value)
                .ok_or_else(|| format!("actor value {actor_value} is not in the tag catalog"))?;
            if !opening_tagged[index] {
                return Err(format!(
                    "locked skill {actor_value} is not an opening class tag"
                ));
            }
            if locked[index] {
                return Err(format!("duplicate locked tag skill {actor_value}"));
            }
            locked[index] = true;
        }

        Ok(Self {
            actor_values,
            opening_tagged,
            selected,
            locked,
            max_points,
            points_used: points_used_at_open,
            tag_bonus,
            closed: false,
        })
    }

    fn skill_index(&self, actor_value: u16) -> Option<usize> {
        skill_index(&self.actor_values, actor_value)
    }

    pub fn selected_count(&self) -> usize {
        self.selected.iter().filter(|selected| **selected).count()
    }

    /// Native counter-based budget. It intentionally does not derive from
    /// selected_count because editing mode may display existing selected rows
    /// without counting them as points used.
    pub fn points_used(&self) -> i32 {
        self.points_used
    }

    pub fn points_remaining(&self) -> i32 {
        self.max_points - self.points_used
    }

    pub fn is_tagged(&self, actor_value: u16) -> bool {
        self.skill_index(actor_value)
            .map_or(false, |index| self.selected[index])
    }

    pub fn is_locked(&self, actor_value: u16) -> bool {
        self.skill_index(actor_value)
            .map_or(false, |index| self.locked[index])
    }

    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// The change to this skill's tag-derived AV component versus menu-open.
    pub fn av_delta(&self, actor_value: u16) -> Option<f64> {
        self.skill_index(actor_value).map(|index| {
            ((if self.selected[index] { 1.0 } else { 0.0 })
                - (if self.opening_tagged[index] { 1.0 } else { 0.0 }))
                * self.tag_bonus
        })
    }

    /// Vanilla CharGenMenu option id 9 toggles the selected ListBox row.
    pub fn click_skill(&mut self, actor_value: u16) -> TagSkillsEvent {
        if self.closed {
            return TagSkillsEvent::Ignored;
        }
        let Some(index) = self.skill_index(actor_value) else {
            return TagSkillsEvent::UnknownSkill;
        };
        if self.selected[index] {
            if self.locked[index] {
                return TagSkillsEvent::Locked;
            }
            self.selected[index] = false;
            self.points_used -= 1;
            let after = self.av_delta(actor_value).unwrap_or(0.0);
            TagSkillsEvent::Unpicked {
                actor_value,
                av_delta: after,
            }
        } else {
            if self.points_used >= self.max_points || self.selected_count() >= MAX_TAG_SLOTS {
                return TagSkillsEvent::LimitReached;
            }
            self.selected[index] = true;
            self.points_used += 1;
            let after = self.av_delta(actor_value).unwrap_or(0.0);
            TagSkillsEvent::Picked {
                actor_value,
                av_delta: after,
            }
        }
    }

    /// Dispatch the native CharGenMenu click IDs relevant to tag selection.
    pub fn click(&mut self, option_id: u32, actor_value: u16) -> TagSkillsEvent {
        match option_id {
            SKILL_ROW_OPTION_ID => self.click_skill(actor_value),
            CLOSE_OPTION_ID => self.close(TagSkillsCloseReason::Confirm),
            _ => TagSkillsEvent::Ignored,
        }
    }

    /// Native CharGenMenu::HandleButton button 11 routes through close tile 6.
    /// The host should call this only when the menu's native back tile is active.
    pub fn gamepad_back(&mut self, button: u32) -> TagSkillsEvent {
        if button == GAMEPAD_BACK_BUTTON {
            self.close(TagSkillsCloseReason::Back)
        } else {
            TagSkillsEvent::Ignored
        }
    }

    /// Call only after the native confirm tile has accepted the click.
    pub fn confirm(&mut self) -> TagSkillsEvent {
        self.close(TagSkillsCloseReason::Confirm)
    }

    /// Back uses the same native close/commit path; it does not discard selection.
    /// Call only when the native back/close tile is active.
    pub fn back(&mut self) -> TagSkillsEvent {
        self.close(TagSkillsCloseReason::Back)
    }

    fn close(&mut self, reason: TagSkillsCloseReason) -> TagSkillsEvent {
        if self.closed {
            return TagSkillsEvent::Ignored;
        }
        self.closed = true;
        let mut tagged = [0; MAX_TAG_SLOTS];
        let mut tagged_count = 0;
        let mut av_deltas = [0.0; TAG_SKILL_COUNT];
        for (index, actor_value) in self.actor_values.iter().copied().enumerate() {
            if self.selected[index] {
                if tagged_count < MAX_TAG_SLOTS {
                    tagged[tagged_count] = actor_value;
                    tagged_count += 1;
                }
            }
            av_deltas[index] = ((if self.selected[index] { 1.0 } else { 0.0 })
                - (if self.opening_tagged[index] { 1.0 } else { 0.0 }))
                * self.tag_bonus;
        }
        TagSkillsEvent::Closed {
            reason,
            commit: TagSkillsCommit {
                actor_values: self.actor_values,
                tagged,
                tagged_count,
                av_deltas,
            },
        }
    }

    /// CharGenMenu::SetDisplayString: permanent AV (which already contains
    /// opening tag bonuses) minus that old tag bonus, plus the second tile
    /// component and the current selected bonus; then truncate and clamp.
    pub fn displayed_skill_value(
        &self,
        skill_index: usize,
        permanent_av: f64,
        secondary_component: f64,
    ) -> Option<i32> {
        if skill_index >= TAG_SKILL_COUNT
            || !permanent_av.is_finite()
            || !secondary_component.is_finite()
        {
            return None;
        }
        let old_bonus = if self.opening_tagged[skill_index] {
            self.tag_bonus
        } else {
            0.0
        };
        let new_bonus = if self.selected[skill_index] {
            self.tag_bonus
        } else {
            0.0
        };
        let value = permanent_av - old_bonus + secondary_component + new_bonus;
        if !value.is_finite() {
            return None;
        }
        Some(value.trunc().clamp(0.0, 100.0) as i32)
    }

    /// Write the native row traits: `_selected` is 1/0 and `_ValueString` is
    /// the formatted skill value. The renderer remains outside this driver.
    pub fn sync_tiles(
        &self,
        menu: &mut MenuInstance,
        bindings: &TagSkillsBindings<'_>,
        permanent_avs: &[f64; TAG_SKILL_COUNT],
        secondary_components: &[f64; TAG_SKILL_COUNT],
    ) -> Result<(), String> {
        for index in 0..TAG_SKILL_COUNT {
            let tile = bindings.rows[index];
            let selected = if self.selected[index] { 1.0 } else { 0.0 };
            if !menu.set_trait_index(tile, "_selected", MenuValue::Number(selected)) {
                return Err(format!("tag-skill tile index {tile} is no longer valid"));
            }
            let value = self
                .displayed_skill_value(index, permanent_avs[index], secondary_components[index])
                .ok_or_else(|| format!("non-finite display value for actor value {}", self.actor_values[index]))?;
            if !menu.set_trait_text_index(tile, "_ValueString", &value.to_string()) {
                return Err(format!("tag-skill tile index {tile} is no longer valid"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Hand-built actor-value fixture in the observed English vanilla order.
    // Runtime rows/names are supplied from the game's actor-value table.
    fn catalog() -> TagSkillCatalog<'static> {
        [
            TagSkillDefinition { actor_value: 32, name: "Barter" },
            TagSkillDefinition { actor_value: 34, name: "Energy Weapons" },
            TagSkillDefinition { actor_value: 35, name: "Explosives" },
            TagSkillDefinition { actor_value: 41, name: "Guns" },
            TagSkillDefinition { actor_value: 36, name: "Lockpick" },
            TagSkillDefinition { actor_value: 37, name: "Medicine" },
            TagSkillDefinition { actor_value: 38, name: "Melee Weapons" },
            TagSkillDefinition { actor_value: 39, name: "Repair" },
            TagSkillDefinition { actor_value: 40, name: "Science" },
            TagSkillDefinition { actor_value: 42, name: "Sneak" },
            TagSkillDefinition { actor_value: 43, name: "Speech" },
            TagSkillDefinition { actor_value: 44, name: "Survival" },
            TagSkillDefinition { actor_value: 45, name: "Unarmed" },
        ]
    }

    #[test]
    fn picks_three_rejects_fourth_unpicks_replaces_and_commits_av_deltas() {
        let skills = catalog();
        let mut driver = TagSkillsDriver::new(&skills).unwrap();
        assert_eq!(
            driver.click_skill(32),
            TagSkillsEvent::Picked { actor_value: 32, av_delta: 15.0 },
        );
        assert_eq!(
            driver.click_skill(34),
            TagSkillsEvent::Picked { actor_value: 34, av_delta: 15.0 },
        );
        assert_eq!(
            driver.click_skill(35),
            TagSkillsEvent::Picked { actor_value: 35, av_delta: 15.0 },
        );
        assert_eq!(driver.selected_count(), 3);
        assert_eq!(driver.points_remaining(), 0);
        assert_eq!(driver.click_skill(41), TagSkillsEvent::LimitReached);

        assert_eq!(
            driver.click_skill(34),
            TagSkillsEvent::Unpicked { actor_value: 34, av_delta: 0.0 }, // c-357: net change from the opening tags (none) after unpicking
        );
        assert_eq!(driver.selected_count(), 2);
        assert_eq!(driver.points_remaining(), 1);
        assert_eq!(
            driver.click_skill(36),
            TagSkillsEvent::Picked { actor_value: 36, av_delta: 15.0 },
        );
        assert_eq!(driver.selected_count(), 3);

        let commit = match driver.confirm() {
            TagSkillsEvent::Closed { reason: TagSkillsCloseReason::Confirm, commit } => commit,
            other => panic!("expected confirm close, got {other:?}"),
        };
        assert_eq!(commit.tagged_count, 3);
        assert_eq!(&commit.tagged[..3], &[32, 35, 36]);
        assert_eq!(commit.av_delta(32), Some(15.0));
        assert_eq!(commit.av_delta(34), Some(0.0));
        assert_eq!(commit.av_delta(35), Some(15.0));
        assert_eq!(commit.av_delta(36), Some(15.0));

        let mut current_avs = [40.0; TAG_SKILL_COUNT];
        commit.apply_cached_av_deltas(&mut current_avs);
        assert_eq!(current_avs[0], 55.0); // Barter
        assert_eq!(current_avs[1], 40.0); // Energy Weapons was unpicked
        assert_eq!(current_avs[2], 55.0); // Explosives
        assert_eq!(current_avs[4], 55.0); // Lockpick
        assert!(driver.is_closed());
        assert_eq!(driver.click_skill(41), TagSkillsEvent::Ignored);
    }

    #[test]
    fn existing_locked_tags_cannot_be_removed_and_close_only_returns_changes() {
        let skills = catalog();
        let mut driver = TagSkillsDriver::with_options(
            &skills,
            &[32, 34, 35],
            &[32],
            true,
            3,
            3,
            15.0,
        )
        .unwrap();
        assert_eq!(driver.click_skill(32), TagSkillsEvent::Locked);
        assert_eq!(
            driver.click_skill(34),
            TagSkillsEvent::Unpicked { actor_value: 34, av_delta: -15.0 },
        );
        let commit = match driver.confirm() {
            TagSkillsEvent::Closed { commit, .. } => commit,
            other => panic!("expected close, got {other:?}"),
        };
        assert_eq!(&commit.tagged[..commit.tagged_count], &[32, 35]);
        assert_eq!(commit.av_delta(32), Some(0.0));
        assert_eq!(commit.av_delta(34), Some(-15.0));
        assert_eq!(commit.av_delta(35), Some(0.0));
    }

    #[test]
    fn back_uses_the_same_native_close_and_commits_selection() {
        let skills = catalog();
        let mut driver = TagSkillsDriver::new(&skills).unwrap();
        assert!(matches!(driver.click_skill(45), TagSkillsEvent::Picked { .. }));
        let event = driver.gamepad_back(GAMEPAD_BACK_BUTTON);
        match event {
            TagSkillsEvent::Closed { reason: TagSkillsCloseReason::Back, commit } => {
                assert_eq!(commit.tagged_count, 1);
                assert_eq!(commit.tagged[0], 45);
            }
            other => panic!("expected back close, got {other:?}"),
        }
    }

    #[test]
    fn displayed_value_replaces_the_opening_tag_bonus_without_touching_special() {
        let skills = catalog();
        let mut driver = TagSkillsDriver::with_options(
            &skills, &[32], &[], true, 3, 1, 15.0,
        ).unwrap();
        assert_eq!(driver.displayed_skill_value(0, 60.0, 0.0), Some(60));
        assert_eq!(
            driver.click_skill(32),
            TagSkillsEvent::Unpicked { actor_value: 32, av_delta: -15.0 },
        );
        assert_eq!(driver.displayed_skill_value(0, 60.0, 0.0), Some(45));
        assert_eq!(driver.displayed_skill_value(1, 200.0, 0.0), Some(100));
    }

    #[test]
    fn hidden_opening_tag_is_subtracted_then_reselected_without_net_bonus() {
        let skills = catalog();
        let mut driver = TagSkillsDriver::with_options(
            &skills, &[32], &[32], false, 3, 0, 15.0,
        ).unwrap();
        // Permanent AV contains the opening tag bonus even though the row is
        // initially unselected in only-add-values mode.
        assert_eq!(driver.displayed_skill_value(0, 60.0, 0.0), Some(45));
        assert_eq!(
            driver.click_skill(32),
            TagSkillsEvent::Picked { actor_value: 32, av_delta: 0.0 },
        );
        assert_eq!(driver.displayed_skill_value(0, 60.0, 0.0), Some(60));
        assert_eq!(driver.click_skill(32), TagSkillsEvent::Locked);
        let commit = match driver.confirm() {
            TagSkillsEvent::Closed { commit, .. } => commit,
            other => panic!("expected close, got {other:?}"),
        };
        assert_eq!(commit.av_delta(32), Some(0.0));
    }

    #[test]
    fn catalog_rejects_duplicates_and_blank_source_names() {
        let mut skills = catalog();
        skills[1].actor_value = skills[0].actor_value;
        assert!(validate_catalog(&skills).is_err());
        let mut skills = catalog();
        skills[0].name = " ";
        assert!(validate_catalog(&skills).is_err());
    }
}
