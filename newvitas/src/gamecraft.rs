//! Crafting: the recipe menu a workbench, a campfire or a reloading bench opens
//! (`ShowRecipeMenu`, MenuMode 1077: NVForever's `fnv_game::crafting` keeps the recipes,
//! their categories and the request; New Vitas draws the menu and makes the recipe)
//! [NVForever docs/spec-notes/crafting.md].
//!
//! The menu lists the recipes the station's category (or subcategory) holds whose
//! conditions pass for the player, by name, "Antivenom (2)" when more than one is made;
//! for the chosen one the skill it needs and the ingredients, each "name (have/need)",
//! dimmer when short; under the list the first output's picture and figures. Making a
//! recipe takes its ingredients from the player and gives its outputs, once or as many
//! times as asked (the quantity prompt when more than one can be made).

use crate::gamelayer::GameLayer;
use fnv_game::crafting::{self, RecipeDef};
use fnv_sim::FormId;
use std::cell::Cell;

/// The recipe menu open: the station and its category, the row chosen, the subcategory
/// filter (0 all, else the index in the menu's subcategories plus one), the list's scroll,
/// the quantity prompt (the recipe, how many, the most), the last message.
pub struct CraftSession {
    pub station: Option<u32>,
    pub category: u32,
    pub sel: usize,
    pub filter: usize,
    pub scroll: Cell<f32>,
    pub quantity: Option<(u32, i32, i32)>,
    pub msg: String,
    /// What the menu lists, read when it opens and after each making (the recipes'
    /// conditions are not run every frame).
    pub view: CraftView,
}

impl CraftSession {
    pub fn new(station: Option<u32>, category: u32, view: CraftView) -> CraftSession {
        CraftSession { station, category, sel: 0, filter: 0, scroll: Cell::new(0.0), quantity: None, msg: String::new(), view }
    }
}

/// A recipe as the menu shows it.
#[derive(Clone, Debug)]
pub struct RecipeRow {
    pub form: u32,
    /// "Name" or "Name (n)" when more than one is made.
    pub label: String,
    /// Its subcategory (the filter's arrows step through them).
    pub subcategory: Option<u32>,
    /// Whether the player has the skill and every ingredient for one making, and how
    /// many makings the ingredients allow.
    pub can: bool,
    pub times: u32,
    /// The skill: its name, the player's value, the level asked.
    pub skill: Option<(String, u32, u32)>,
    /// Each ingredient: its name, how many the player has, how many one making takes.
    pub ingredients: Vec<(String, u32, u32)>,
    /// The first output.
    pub output: Option<u32>,
}

/// The menu's content: the category's name (where it is made), the subcategories the
/// recipes fall in (id, name), the recipes.
pub struct CraftView {
    pub made_at: String,
    pub subcategories: Vec<(u32, String)>,
    pub rows: Vec<RecipeRow>,
}

impl CraftView {
    /// The rows under filter `filter` (0 all).
    pub fn shown(&self, filter: usize) -> Vec<&RecipeRow> {
        let sub = filter.checked_sub(1).and_then(|i| self.subcategories.get(i)).map(|s| s.0);
        self.rows.iter().filter(|r| sub.is_none() || r.subcategory == sub).collect()
    }

    /// The title over the list: the filter's subcategory, else none (the menu's own word).
    pub fn filter_name(&self, filter: usize) -> Option<&str> {
        filter.checked_sub(1).and_then(|i| self.subcategories.get(i)).map(|s| s.1.as_str())
    }
}

impl GameLayer {
    /// The recipe menu a script opened (ShowRecipeMenu), if any: the station and the
    /// category.
    pub fn take_recipe_menu(&mut self) -> Option<(Option<u32>, u32)> {
        let GameLayer::Running(g, ..) = self else { return None };
        if g.recipe_requests.is_empty() {
            return None;
        }
        let r = g.recipe_requests.remove(0);
        Some((r.station.map(|s| s.0), r.category.0))
    }

    /// A teammate's inventory a script opened (OpenTeammateContainer), if any.
    pub fn take_teammate_container(&mut self) -> Option<u32> {
        let GameLayer::Running(g, ..) = self else { return None };
        (!g.teammate_containers.is_empty()).then(|| g.teammate_containers.remove(0).0)
    }

    /// What the recipe menu on `category` lists.
    pub fn craft_view(&mut self, category: u32) -> CraftView {
        let GameLayer::Running(g, ..) = self else { return CraftView { made_at: String::new(), subcategories: Vec::new(), rows: Vec::new() } };
        let cat = FormId(category);
        let made_at = g.data.recipe_categories.get(&cat).map(|c| c.name.clone()).unwrap_or_default();
        let mut recipes: Vec<RecipeDef> = g.data.recipes.values().filter(|r| r.listed_under(cat)).cloned().collect();
        recipes.retain(|r| g.recipe_conditions_pass(r.form) && conditions_pass(g, r));
        recipes.sort_by(|a, b| a.name.cmp(&b.name));
        let forms = g.world.forms;
        let name_of = |g: &fnv_game::Game<'static>, id: FormId| forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
        let mut subcategories: Vec<(u32, String)> = Vec::new();
        let mut rows = Vec::new();
        for r in &recipes {
            let have = |g: &mut fnv_game::Game<'static>, id: FormId| g.world.inventory_mut(FormId::PLAYER_REF).map(|i| i64::from(i.count(id))).unwrap_or(0);
            let counts: Vec<(FormId, i64)> = r.ingredients.iter().map(|&(id, _)| (id, have(g, id))).collect();
            let have_of = |id: FormId| counts.iter().find(|c| c.0 == id).map_or(0, |c| c.1);
            // The skill's value now (the check reads it through a plain closure).
            let skill_now = r.skill.map_or(0.0, |(av, _)| g.actor_value_now(FormId::PLAYER_REF, av));
            let skill = r.skill.map(|(av, level)| (crafting::skill_name(av).to_string(), skill_now.max(0.0).floor() as u32, level));
            let missing = crafting::missing(r, 1, |_| skill_now, have_of);
            let times = if missing.is_empty() { crafting::times_possible(r, have_of).min(999) } else { 0 };
            let ingredients = r.ingredients.iter().map(|&(id, n)| (name_of(g, id), have_of(id).max(0) as u32, crafting::recipe_count(n))).collect();
            let label = if r.made() > 1 { format!("{} ({})", r.name, r.made()) } else { r.name.clone() };
            if let Some(sub) = r.subcategory.filter(|s| *s != cat) {
                if !subcategories.iter().any(|s| s.0 == sub.0) {
                    let n = g.data.recipe_categories.get(&sub).map(|c| c.name.clone()).unwrap_or_default();
                    subcategories.push((sub.0, n));
                }
            }
            rows.push(RecipeRow { form: r.form.0, label, subcategory: r.subcategory.map(|s| s.0), can: missing.is_empty(), times, skill, ingredients, output: r.outputs.first().map(|o| o.0 .0) });
        }
        subcategories.sort_by(|a, b| a.1.cmp(&b.1));
        CraftView { made_at, subcategories, rows }
    }

    /// Makes recipe `form` `times` times: its ingredients leave the player's inventory and
    /// its outputs come in. The outputs' lines ("Antivenom (2) added"), or why it could
    /// not be made.
    pub fn craft(&mut self, form: u32, times: u32) -> Result<Vec<String>, String> {
        let GameLayer::Running(g, ..) = self else { return Err(String::new()) };
        let r = g.data.recipes.get(&FormId(form)).cloned().ok_or_else(|| format!("no recipe {form:08X}"))?;
        let times = times.max(1);
        let have = |g: &mut fnv_game::Game<'static>, id: FormId| g.world.inventory_mut(FormId::PLAYER_REF).map(|i| i64::from(i.count(id))).unwrap_or(0);
        let counts: Vec<(FormId, i64)> = r.ingredients.iter().map(|&(id, _)| (id, have(g, id))).collect();
        let skill_now = r.skill.map_or(0.0, |(av, _)| g.actor_value_now(FormId::PLAYER_REF, av));
        let missing = crafting::missing(&r, times, |_| skill_now, |id| counts.iter().find(|c| c.0 == id).map_or(0, |c| c.1));
        if let Some(m) = missing.first() {
            return Err(match m {
                crafting::Missing::Skill(av, have, need) => format!("{} {have}/{need}", crafting::skill_name(*av)),
                crafting::Missing::Ingredient(id, have, need) => format!("{} {have}/{need}", g.data.name(*id)),
            });
        }
        for &(id, n) in &r.ingredients {
            let k = (crafting::recipe_count(n) * times) as i32;
            if k > 0 {
                let _ = g.world.remove_item(FormId::PLAYER_REF, id, k);
            }
        }
        let forms = g.world.forms;
        let mut lines = Vec::new();
        for &(id, n) in &r.outputs {
            let k = (crafting::recipe_count(n) * times) as i32;
            if k > 0 && g.world.add_item(FormId::PLAYER_REF, id, k).is_ok() {
                let name = forms.get(id).and_then(|f| f.name.clone()).filter(|n| !n.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
                lines.push(if k > 1 { format!("{name} ({k}) added") } else { format!("{name} added") });
            }
        }
        g.count_stat(fnv_game::misc_stats::ITEMS_CRAFTED, f64::from(times));
        Ok(lines)
    }

    /// The recipe menu closes in NVForever's game.
    pub fn craft_close(&mut self) {
        if let GameLayer::Running(g, ..) = self {
            if g.menu == Some(crafting::RECIPE_MENU) {
                g.close_menu();
            }
        }
    }
}

/// A recipe's own visibility conditions (its CTDAs) pass for the player.
fn conditions_pass(g: &mut fnv_game::Game<'static>, r: &RecipeDef) -> bool {
    r.conditions.is_empty() || g.conditions_pass(&r.conditions, Some(FormId::PLAYER_REF), None, "recipe")
}
