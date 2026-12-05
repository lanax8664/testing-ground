//! Baker-side Fallout: New Vegas menu trait evaluator.
//!
//! This module builds on `crate::menus` (the dependency-free XML reader) and
//! deliberately keeps menu evaluation separate from XML parsing. It repairs
//! the vanilla menu loader's permissive end-tag behaviour, expands includes
//! and script-requested template instances, resolves entity shortcuts, and folds
//! the documented trait operators in source order until the tile values stop
//! changing.
//!
//! The screen defaults to 960x544. Runtime-only values (UI input/io traits and
//! `&-sName;` string settings) are supplied by `MenuEnvironment`; no game text
//! or controller state is fabricated here.
//!
//! Unlike the original offline-only implementation, `MenuInstance` retains
//! the parsed/expanded tile tree and accepts live trait writes between folds.
//! The evaluator remains renderer-independent and uses no filesystem APIs.


// SELF-CHECK (Request 50-A)
// Calls: menus::parse_document (menus.rs); evaluate_trait_source/apply_operator/resolve_source (menu_eval.rs).
// Runtime API: MenuEnvironment::template_instances and TemplateInstance (menu_eval.rs); no guessed engine APIs.
// Not verified: native HP/Compass tile-creation call sites and exact template IDs.
// First real-data test: compare HUDMainMenu tile paths/counts, then check ActionPoints and HitPoints/compass_window children.
use crate::menus::{self, XmlNode};
use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write as FmtWrite;

const DEFAULT_SCREEN_WIDTH: f64 = 960.0;
const DEFAULT_SCREEN_HEIGHT: f64 = 544.0;
const MAX_INCLUDE_DEPTH: usize = 64;
/// Hard safety cap. The actual iteration budget is derived from the flattened
/// tile count, so dependency chains are not arbitrarily limited to 64 levels.
const MAX_FIXED_POINT_PASSES: usize = 4096;

/// c-120: vanilla hud_main_menu.xml contains `<systemcolor</systemcolor>` (a start tag
/// with no `>`); the game's loader accepts it as an empty element. Generic repair:
/// `<name</name>` → `<name></name>` for any tag name.
fn repair_unclosed_start_tags(text: &str) -> String {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 8);
    let mut i = 0;
    let mut last = 0;
    while i < b.len() {
        if b[i] == b'<' {
            let start = i + 1;
            let mut j = start;
            while j < b.len() && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'.') { j += 1; }
            let name = &text[start..j];
            if j > start && text[j..].starts_with("</") && text[j + 2..].starts_with(name) {
                out.push_str(&text[last..j]);
                out.push('>');
                last = j;
            }
            i = j.max(i + 1);
        } else {
            i += 1;
        }
    }
    out.push_str(&text[last..]);
    out
}

// menus::decode_entities lower-cases unknown entity names before preserving
// them, so these spellings intentionally remain lower-case.
const TRUE_ENTITY_SENTINEL: &str = "__fnv_menu_true_1__";
const FALSE_ENTITY_SENTINEL: &str = "__fnv_menu_false_0__";

const TILE_TAGS: &[&str] = &[
    "menu", "rect", "image", "text", "nif", "hotrect", "window", "radial",
];
const OPERATOR_TAGS: &[&str] = &[
    "copy", "add", "sub", "mul", "mult", "div", "mod", "min", "max", "abs",
    "ceil", "floor", "round", "rand", "and", "or", "not", "eq", "neq", "lt", "gt",
    "lte", "gte", "onlyif", "onlyifnot", "sqrt", "pow", "sin", "cos", "tan",
    "asin", "acos", "atan", "log", "land", "lor", "shl", "shr", "bt", "recipr", "neg",
];

/// A trait value is either numeric or textual, as in the original tile system.
#[derive(Debug, Clone)]
pub enum MenuValue {
    Number(f64),
    Text(String),
}

impl PartialEq for MenuValue {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(a), Self::Number(b)) => a.to_bits() == b.to_bits(),
            (Self::Text(a), Self::Text(b)) => a == b,
            _ => false,
        }
    }
}

impl MenuValue {
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(v) => Some(*v),
            Self::Text(v) => v.trim().parse::<f64>().ok(),
        }
    }

    pub fn as_text(&self) -> String {
        match self {
            Self::Number(v) if v.is_finite() => {
                if *v == 0.0 { "0".to_owned() } else { v.to_string() }
            }
            Self::Number(v) => v.to_string(),
            Self::Text(v) => v.clone(),
        }
    }

    /// Engine truth (`Tile::Value::CalculateValue`, nv-rs bsmenu/tile.rs): any
    /// float other than 0 is true; `&true;` = 1, `&false;` = 0, and the
    /// comparison and logic operators answer 1 or 0. A non-numeric string
    /// counts as true.
    pub fn is_true(&self) -> bool {
        match self {
            Self::Number(v) => *v != 0.0,
            Self::Text(v) => v.trim().parse::<f64>().map_or(!v.trim().is_empty(), |n| n != 0.0),
        }
    }
}

/// Dynamic values which cannot be recovered from menu XML alone.
///
/// `resolve_game_string` receives the full spelling after the ampersand and
/// before the semicolon, e.g. `-sAccept`. Implementations should resolve it
/// against the game's string GameSettings table (an `s`-prefixed GMST has a
/// string DATA value). This is separate from the tile traits in
/// `menus\\globals.xml`, which are loaded by `MenuInstance::load`.
///
/// `io_trait` provides values exposed by the engine's menu IO tile (mouse,
/// controller, input and mod-defined IO traits). `screen_trait` can add
/// engine-specific screen traits beyond width/height.
pub trait MenuEnvironment {
    fn resolve_game_string(&self, _entity: &str) -> Option<String> { None }
    fn io_trait(&self, _trait_name: &str) -> Option<MenuValue> { None }
    fn screen_trait(&self, _trait_name: &str) -> Option<MenuValue> { None }

    /// Resolve a source in another already-loaded menu, principally the
    /// persistent HUDMainMenu when evaluating a non-HUD menu. Same-menu named
    /// containers are resolved directly from the parsed tile tree first.
    fn named_menu_trait(&self, _menu_name: &str, _trait_name: &str) -> Option<MenuValue> { None }

    /// Return the engine RNG's integer result in `0..upper_exclusive` for the
    /// standard `<rand>` directive. `None` means no RNG is available; the
    /// evaluator then preserves the prior value and emits a warning.
    fn random_integer(&self, _upper_exclusive: u32) -> Option<u32> { None }

    /// Supply the concrete AddTileFromTemplate calls that have already been
    /// observed while running menu scripts. XML only defines a template; it
    /// does not instantiate one. Keeping the calls explicit avoids guessing
    /// which script branches execute or inventing tile names.
    fn template_instances(&self, _menu_path: &str) -> Vec<TemplateInstance> { Vec::new() }

    /// Laid-out size of a text tile (`TileText::MakeNode` → `Font::CreateText`):
    /// the engine overwrites a text tile's `width`/`height` with the widest
    /// line and the text height after wrapping at `wrap_width` (0 = none) and
    /// cutting at `wrap_lines` (0 = none). `None` = no fonts available; the
    /// tile keeps its XML values. See `crate::text_layout`.
    fn text_size(&self, _font: f64, _text: &str, _wrap_width: f64, _wrap_lines: f64) -> Option<(f64, f64)> { None }
}

/// Apply the engine's text-tile size rule to one tile's freshly evaluated
/// trait map (string/font/wrapwidth/wraplines → width/height). Runtime writes
/// of width/height win, as a driver write does in the engine.
fn apply_text_size(
    tile: &Tile,
    runtime: &BTreeMap<String, MenuValue>,
    values: &mut BTreeMap<String, MenuValue>,
    environment: &dyn MenuEnvironment,
) {
    if !tile.kind.eq_ignore_ascii_case("text") { return; }
    let Some(text) = trait_map_value(values, "string").map(MenuValue::as_text) else { return; };
    let number = |name: &str| trait_map_value(values, name).and_then(MenuValue::as_number).unwrap_or(0.0);
    let font = trait_map_value(values, "font").and_then(MenuValue::as_number).unwrap_or(1.0);
    let Some((width, height)) = environment.text_size(font, &text, number("wrapwidth"), number("wraplines")) else { return; };
    if trait_map_value(runtime, "width").is_none() { set_trait_map_value(values, "width", MenuValue::Number(width)); }
    if trait_map_value(runtime, "height").is_none() { set_trait_map_value(values, "height", MenuValue::Number(height)); }
}

/// A script-observed JIP `AddTileFromTemplate` invocation. `parent_path` is
/// the component path of the target container, `template_name` selects the
/// `<template name="...">` definition, and `tile_name` is the optional
/// alternate name passed to the function.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TemplateInstance {
    pub parent_path: String,
    pub template_name: String,
    pub tile_name: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct EmptyMenuEnvironment;
impl MenuEnvironment for EmptyMenuEnvironment {}

#[derive(Debug, Clone, Default)]
pub struct MenuEvaluation {
    pub source_path: String,
    pub screen_width: f64,
    pub screen_height: f64,
    pub passes: usize,
    pub converged: bool,
    pub tiles: Vec<EvaluatedTile>,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Default)]
pub struct EvaluatedTile {
    pub path: String,
    pub name: Option<String>,
    pub kind: String,
    pub x: Option<MenuValue>,
    pub y: Option<MenuValue>,
    pub width: Option<MenuValue>,
    pub height: Option<MenuValue>,
    pub visible: Option<MenuValue>,
    pub alpha: Option<MenuValue>,
    pub depth: Option<MenuValue>,
    pub filename: Option<MenuValue>,
    pub string: Option<MenuValue>,
    /// Parent index in the same evaluated tile slice (the menu root has none).
    /// Vita rendering uses this to apply ancestor `locus` coordinate inheritance.
    pub parent_index: Option<usize>,
    /// Complete post-fold trait values. This is snapshot data: it is rebuilt
    /// only when `evaluate` runs, not read from the XML on every frame.
    pub traits: BTreeMap<String, MenuValue>,
}

#[derive(Debug, Clone)]
pub(crate) struct TraitSource {
    pub(crate) nodes: Vec<XmlNode>,
}

#[derive(Debug, Clone)]
pub(crate) struct Tile {
    pub(crate) name: Option<String>,
    pub(crate) kind: String,
    pub(crate) parent: Option<usize>,
    pub(crate) children: Vec<usize>,
    pub(crate) path: String,
    pub(crate) source_traits: BTreeMap<String, TraitSource>,
}

/// c-P1: read-only view of the retained tree for `menu_retained::RetainedMenu`'s compiler.
pub(crate) struct RetainedParts<'a> {
    pub(crate) tiles: &'a [Tile],
    pub(crate) main_root_index: usize,
    pub(crate) main_tile_count: usize,
    pub(crate) globals_root_index: Option<usize>,
    pub(crate) screen_width: f64,
    pub(crate) screen_height: f64,
    pub(crate) base_values: &'a [BTreeMap<String, MenuValue>],
    pub(crate) runtime_values: &'a [BTreeMap<String, MenuValue>],
    /// Fixed-point values of the last `evaluate`/`evaluate_incremental` (all tiles, globals included).
    pub(crate) current_values: &'a [BTreeMap<String, MenuValue>],
}

#[derive(Debug, Clone)]
pub(crate) enum SourceRef {
    Tile(usize),
    Screen,
    Io,
    Globals,
}

/// A parsed, include-expanded, template-expanded menu that can be evaluated
/// repeatedly after the engine writes live traits.
///
/// `load` performs XML parsing, include reads, template expansion, and tree
/// flattening once. Each `evaluate` call allocates fresh value maps and output
/// tiles and clones maps for fixed-point passes; it does not re-read or
/// re-parse XML. The allocations are deliberate and bounded by the menu tree
/// and convergence budget; this evaluator is not intended to run every frame.
#[derive(Debug, Clone)]
pub struct MenuInstance {
    source_path: String,
    screen_width: f64,
    screen_height: f64,
    tiles: Vec<Tile>,
    main_root_index: usize,
    main_tile_count: usize,
    // c-222: canonical path → first tile index (tile_index was a linear path compare: 458 µs/frame on PC for the compass, ~60 ms on the Vita)
    path_index: std::collections::HashMap<String, usize>,
    path_index_complete: bool,
    globals_root_index: Option<usize>,
    base_values: Vec<BTreeMap<String, MenuValue>>,
    runtime_values: Vec<BTreeMap<String, MenuValue>>,
    templates: BTreeMap<String, XmlNode>,
    // Dependency graph and retained fixed-point buffers for HUD updates.
    dependents: Vec<Vec<usize>>,
    dirty_tiles: Vec<bool>,
    affected_tiles: Vec<bool>,
    affected_indices: Vec<usize>,
    current_values: Vec<BTreeMap<String, MenuValue>>,
    next_values: Vec<BTreeMap<String, MenuValue>>,
    random_cache: BTreeMap<(usize, usize), u32>,
    pass_warnings: Vec<String>,
    evaluation_initialized: bool,
    last_evaluated_tile_count: usize,
    output_tiles: Vec<EvaluatedTile>,
    load_warnings: Vec<String>,
    warnings: Vec<String>,
    passes: usize,
    converged: bool,
}

impl MenuInstance {
    /// Parse and expand a menu once, retaining its tile tree for subsequent
    /// runtime evaluations. `read_file` must apply the caller's archive/loose
    /// file precedence and returns `(bytes, source_description)`.
    pub fn load<F>(
        menu_path: &str,
        screen_w: f64,
        screen_h: f64,
        mut read_file: F,
        environment: &dyn MenuEnvironment,
    ) -> Result<MenuInstance, String>
    where
        F: FnMut(&str) -> Option<(Vec<u8>, String)>,
    {
        let source_path = normalize_path(menu_path);
        let mut warnings = Vec::new();
        let main_root = load_expanded_root(
            &source_path,
            &mut read_file,
            &mut warnings,
            &mut Vec::new(),
            0,
        )?
        .ok_or_else(|| format!("menu file not found: {source_path}"))?;
        let requires_globals = references_globals_source(&main_root);
        let globals_path = "menus\\globals.xml";
        let globals_root = load_expanded_root(
            globals_path,
            &mut read_file,
            &mut warnings,
            &mut Vec::new(),
            0,
        )?;
        if requires_globals && globals_root.is_none() {
            warnings.push("required menu source missing: menus\\globals.xml".to_owned());
        }

        let mut templates = BTreeMap::new();
        collect_templates(&main_root, &mut templates);
        if let Some(root) = &globals_root { collect_templates(root, &mut templates); }

        // Templates are not XML-level <copy> macros: the documented engine
        // path instantiates them through AddTileFromTemplate at script runtime.
        // Expand only concrete invocations provided by the caller's trace.
        let instances = environment.template_instances(&source_path);
        if !templates.is_empty() && instances.is_empty() {
            warnings.push(format!(
                "{} template definitions found; none instantiated because no AddTileFromTemplate script trace was supplied",
                templates.len()
            ));
        }
        let mut expanded_main = main_root;
        for instance in &instances {
            let Some(template) = templates.get(&instance.template_name.to_ascii_lowercase()) else {
                warnings.push(format!("unresolved AddTileFromTemplate template '{}'", instance.template_name));
                continue;
            };
            if !append_template_instance(&mut expanded_main, template, instance) {
                warnings.push(format!(
                    "AddTileFromTemplate target container '{}' not found for template '{}'",
                    instance.parent_path, instance.template_name
                ));
            }
        }

        let mut tiles = Vec::new();
        let main_root_index = flatten_tile_tree(&expanded_main, None, &mut tiles);
        let main_tile_count = tiles.len();
        let globals_root_index = globals_root.as_ref().map(|root| flatten_tile_tree(root, None, &mut tiles));

        let width = if screen_w.is_finite() && screen_w > 0.0 { screen_w } else { DEFAULT_SCREEN_WIDTH };
        let height = if screen_h.is_finite() && screen_h > 0.0 { screen_h } else { DEFAULT_SCREEN_HEIGHT };
        let base_values = seed_values(&tiles, environment, &mut warnings);
        let tile_count = tiles.len();
        let dependents = build_tile_dependents(&tiles, main_root_index, globals_root_index);
        let empty_values = vec![BTreeMap::new(); tile_count];
        let runtime_values = vec![BTreeMap::new(); tiles.len()];
        let mut instance = MenuInstance {
            source_path,
            screen_width: width,
            screen_height: height,
            tiles,
            main_root_index,
            main_tile_count,
            globals_root_index,
            base_values,
            runtime_values,
            templates,
            path_index: std::collections::HashMap::new(),
            path_index_complete: false,
            dependents,
            dirty_tiles: vec![false; tile_count],
            affected_tiles: vec![false; tile_count],
            affected_indices: Vec::with_capacity(tile_count),
            current_values: empty_values.clone(),
            next_values: empty_values,
            random_cache: BTreeMap::new(),
            pass_warnings: Vec::with_capacity(16),
            evaluation_initialized: false,
            last_evaluated_tile_count: 0,
            output_tiles: Vec::new(),
            load_warnings: warnings.clone(),
            warnings,
            passes: 0,
            converged: false,
        };
        instance.rebuild_path_index();
        Ok(instance)
    }

    /// Write or replace a runtime trait on a tile. Paths are case-insensitive
    /// and accept either `/` or `\\` separators. Returns false if the tile
    /// path does not identify a tile in this menu tree.
    pub fn set_trait(&mut self, tile_path: &str, trait_name: &str, value: MenuValue) -> bool {
        let Some(index) = self.tile_index(tile_path) else { return false; };
        if set_trait_map_value(&mut self.runtime_values[index], trait_name, value) {
            self.dirty_tiles[index] = true;
        }
        true
    }
    /// Write a runtime trait by flattened tile index. This is needed for HUD
    /// creation because the original creates repeated same-named children.
    pub fn set_trait_index(&mut self, index: usize, trait_name: &str, value: MenuValue) -> bool {
        if index >= self.main_tile_count || index >= self.runtime_values.len() { return false; }
        if set_trait_map_value(&mut self.runtime_values[index], trait_name, value) {
            self.dirty_tiles[index] = true;
        }
        true
    }
    /// Set a text trait without constructing a new String when the value is unchanged.
    pub fn set_trait_text(&mut self, tile_path: &str, trait_name: &str, value: &str) -> bool {
        let Some(index) = self.tile_index(tile_path) else { return false; };
        if set_trait_map_text(&mut self.runtime_values[index], trait_name, value) {
            self.dirty_tiles[index] = true;
        }
        true
    }
    /// Index form of `set_trait_text` (c-P1: the HUD prompt/notification text writes).
    pub fn set_trait_text_index(&mut self, index: usize, trait_name: &str, value: &str) -> bool {
        if index >= self.main_tile_count || index >= self.runtime_values.len() { return false; }
        if set_trait_map_text(&mut self.runtime_values[index], trait_name, value) {
            self.dirty_tiles[index] = true;
        }
        true
    }
    /// Original flattened XML tile path, used by the on-demand scene snapshot.
    pub fn tile_path(&self, index: usize) -> Option<&str> {
        self.tiles.get(index).map(|tile| tile.path.as_str())
    }
    /// c-P1: borrow the retained tree for the retained draw-list compiler.
    pub(crate) fn retained_parts(&self) -> RetainedParts<'_> {
        RetainedParts {
            tiles: &self.tiles,
            main_root_index: self.main_root_index,
            main_tile_count: self.main_tile_count,
            globals_root_index: self.globals_root_index,
            screen_width: self.screen_width,
            screen_height: self.screen_height,
            base_values: &self.base_values,
            runtime_values: &self.runtime_values,
            current_values: &self.current_values,
        }
    }
    /// Read a raw seed/runtime trait value without running the operator fold.
    /// The HUD meter's `_TotalWidth`, `_ImageWidth`, and `_OriginalX` are
    /// literal template values, so this is sufficient for UpdateMeter.
    pub fn trait_value(&self, tile_path: &str, trait_name: &str) -> Option<MenuValue> {
        let index = self.tile_index(tile_path)?;
        self.runtime_values.get(index).and_then(|map| trait_map_value(map, trait_name)).cloned()
            .or_else(|| self.base_values.get(index).and_then(|map| trait_map_value(map, trait_name)).cloned())
    }

        /// Read a raw seed/runtime trait value by flattened tile index.
        /// Unlike `trait_value`, this distinguishes repeated XML template instances.
        pub fn trait_value_index(&self, index: usize, trait_name: &str) -> Option<MenuValue> {
            if index >= self.main_tile_count {
                return None;
            }
            self.runtime_values
                .get(index)
                .and_then(|map| trait_map_value(map, trait_name))
                .cloned()
                .or_else(|| {
                    self.base_values
                        .get(index)
                        .and_then(|map| trait_map_value(map, trait_name))
                        .cloned()
                })
        }
    /// Names of XML template definitions retained from the expanded menu and
    /// its globals include. Names are canonical lower-case map keys.
    pub fn template_names(&self) -> impl Iterator<Item = &str> {
        self.templates.keys().map(|name| name.as_str())
    }
    /// Add a concrete template instance under a path in the main menu tree.
    pub fn add_template_instance(
        &mut self,
        parent_path: &str,
        template_name: &str,
        tile_name: Option<&str>,
    ) -> Result<usize, String> {
        let parent_index = self.tile_index(parent_path).ok_or_else(|| {
            format!("AddTileFromTemplate target container '{parent_path}' not found")
        })?;
        self.add_template_instance_at_index(parent_index, template_name, tile_name)
    }

    /// Index form used for same-named HUD parents whose component paths are
    /// ambiguous (notably the three compass_icon_group instances).
    pub(crate) fn add_template_instance_at_index(
        &mut self,
        parent_index: usize,
        template_name: &str,
        tile_name: Option<&str>,
    ) -> Result<usize, String> {
        if parent_index >= self.main_tile_count {
            return Err(format!("template parent tile index {parent_index} is outside the main menu tree"));
        }
        let template = self.templates.get(&template_name.to_ascii_lowercase()).cloned()
            .ok_or_else(|| format!("template '{template_name}' not found"))?;
        let mut prototypes: Vec<XmlNode> = template.children.iter()
            .filter(|node| is_tile_tag(&node.name))
            .cloned()
            .collect();
        if let Some(rename) = tile_name {
            if let Some(first) = prototypes.first_mut() { set_attribute(first, "name", rename); }
        }
        if prototypes.is_empty() {
            return Err(format!("template '{template_name}' contains no tile prototypes"));
        }

        // Flatten into a temporary tree rooted at a copy of the real parent.
        // Inserting immediately before globals keeps the main-tree prefix
        // invariant used by tile_index() and evaluate().
        let insertion_index = self.main_tile_count;
        let mut staged = vec![self.tiles[parent_index].clone()];
        staged[0].children.clear();
        // c-176: flatten_tile_tree returns each root's index; it does not register it in the parent's children
        let staged_roots: Vec<usize> = prototypes.iter().map(|prototype| flatten_tile_tree(prototype, Some(0), &mut staged)).collect();
        let new_count = staged.len() - 1;
        let mut ignored_seed_warnings = Vec::new();
        let new_base_values = seed_values(&staged[1..], &EmptyMenuEnvironment, &mut ignored_seed_warnings);
        let mut new_tiles = staged.split_off(1);

        for tile in &mut new_tiles {
            tile.parent = tile.parent.map(|parent| {
                if parent == 0 { parent_index } else { insertion_index + parent - 1 }
            });
            for child in &mut tile.children {
                *child = insertion_index + *child - 1;
            }
        }
        for tile in &mut self.tiles {
            if let Some(parent) = tile.parent {
                if parent >= insertion_index { tile.parent = Some(parent + new_count); }
            }
            for child in &mut tile.children {
                if *child >= insertion_index { *child += new_count; }
            }
        }
        if self.main_root_index >= insertion_index { self.main_root_index += new_count; }
        if let Some(globals_root) = self.globals_root_index.as_mut() {
            if *globals_root >= insertion_index { *globals_root += new_count; }
        }

        self.tiles.splice(insertion_index..insertion_index, new_tiles);
        self.base_values.splice(insertion_index..insertion_index, new_base_values);
        self.runtime_values.splice(
            insertion_index..insertion_index,
            vec![BTreeMap::new(); new_count],
        );
        let new_roots: Vec<usize> = staged_roots.iter()
            .map(|index| insertion_index + *index - 1)
            .collect();
        self.tiles[parent_index].children.extend(new_roots.iter().copied());
        self.main_tile_count += new_count;
        self.rebuild_path_index();
        self.output_tiles.clear();
        let tile_count = self.tiles.len();
        self.dependents = build_tile_dependents(&self.tiles, self.main_root_index, self.globals_root_index);
        self.dirty_tiles.resize(tile_count, false);
        self.dirty_tiles.fill(false);
        self.affected_tiles.resize(tile_count, false);
        self.affected_tiles.fill(false);
        self.affected_indices.clear();
        self.affected_indices.reserve(tile_count);
        self.current_values.clear();
        self.next_values.clear();
        self.evaluation_initialized = false;
        self.last_evaluated_tile_count = 0;
        self.warnings = self.load_warnings.clone();
        self.passes = 0;
        self.converged = false;
        Ok(new_roots[0])
    }

    /// Resolve a full tile component path to its flattened tree index.
    pub fn tile_index(&self, path: &str) -> Option<usize> {
        if self.path_index_complete {
            if let Some(key) = canonical_tile_path(path) {
                return self.path_index.get(&key).copied();
            }
        }
        self.tiles.iter().take(self.main_tile_count).position(|tile| paths_equal(&tile.path, path))
    }
    fn rebuild_path_index(&mut self) {
        self.path_index.clear();
        self.path_index_complete = true;
        for (index, tile) in self.tiles.iter().take(self.main_tile_count).enumerate() {
            match canonical_tile_path(&tile.path) {
                Some(key) => { self.path_index.entry(key).or_insert(index); }
                None => { self.path_index_complete = false; self.path_index.clear(); return; }
            }
        }
    }

    /// Re-evaluate the retained tree using the current runtime writes and the
    /// supplied environment. The returned slice is valid until the next
    /// mutable operation on this instance.
    pub fn evaluate(&mut self, environment: &dyn MenuEnvironment) -> &[EvaluatedTile] {
        let mut initial_values = self.base_values.clone();
        for (index, runtime) in self.runtime_values.iter().enumerate() {
            for (name, value) in runtime {
                initial_values[index].insert(name.clone(), value.clone());
            }
        }

        let mut values = initial_values.clone();
        let mut converged = false;
        let mut passes = 0usize;
        let mut final_pass_warnings = Vec::new();
        let mut random_cache: BTreeMap<(usize, usize), u32> = BTreeMap::new();
        let pass_budget = self.tiles.len().saturating_add(8).max(64).min(MAX_FIXED_POINT_PASSES);

        for pass in 0..pass_budget {
            passes = pass + 1;
            let old = values.clone();
            let mut next = old.clone();
            let mut pass_warnings = Vec::new();
            for tile_index in 0..self.tiles.len() {
                for (trait_name, source) in &self.tiles[tile_index].source_traits {
                    // A live engine write replaces this tile value; do not
                    // re-apply the XML literal/operator on top of that write.
                    if self.runtime_values[tile_index].contains_key(trait_name) {
                        continue;
                    }
                    // Every fold starts from the original XML seed or the most
                    // recent engine write, never the previous pass's result.
                    // This prevents additive traits from drifting on each pass.
                    let prior = initial_values[tile_index].get(trait_name).cloned();
                    let value = evaluate_trait_source(
                        source,
                        prior,
                        tile_index,
                        &self.tiles,
                        &old,
                        self.main_root_index,
                        self.globals_root_index,
                        self.screen_width,
                        self.screen_height,
                        environment,
                        &mut pass_warnings,
                        &mut random_cache,
                    );
                    if let Some(value) = value {
                        next[tile_index].insert(trait_name.clone(), value);
                    }
                }
                apply_text_size(&self.tiles[tile_index], &self.runtime_values[tile_index], &mut next[tile_index], environment);
            }
            final_pass_warnings = pass_warnings;
            if values_equal(&old, &next) {
                values = next;
                converged = true;
                break;
            }
            values = next;
        }

        let mut warnings = self.load_warnings.clone();
        for warning in final_pass_warnings {
            if !warnings.iter().any(|existing| existing == &warning) {
                warnings.push(warning);
            }
        }
        if !converged {
            warnings.push(format!(
                "trait evaluation did not reach a fixed point after {passes} passes (budget {pass_budget}); cyclic or externally varying references may remain unresolved"
            ));
        }
        let mut output_tiles = Vec::with_capacity(self.main_tile_count);
        for (index, tile) in self.tiles.iter().enumerate().take(self.main_tile_count) {
            output_tiles.push(EvaluatedTile {
                path: tile.path.clone(),
                name: tile.name.clone(),
                kind: tile.kind.clone(),
                x: values[index].get("x").cloned(),
                y: values[index].get("y").cloned(),
                width: values[index].get("width").cloned(),
                height: values[index].get("height").cloned(),
                visible: values[index].get("visible").cloned(),
                alpha: values[index].get("alpha").cloned(),
                depth: values[index].get("depth").cloned(),
                filename: values[index].get("filename").cloned(),
                string: values[index].get("string").cloned(),
                parent_index: tile.parent,
                traits: values[index].clone(),
            });
        }

        self.output_tiles = output_tiles;
        self.warnings = warnings;
        self.passes = passes;
        self.converged = converged;
        self.current_values = values;
        self.next_values.clone_from(&self.current_values);
        self.dirty_tiles.fill(false);
        self.affected_tiles.fill(false);
        self.affected_indices.clear();
        self.affected_indices.extend(0..self.main_tile_count);
        self.evaluation_initialized = true;
        self.last_evaluated_tile_count = self.main_tile_count;
        &self.output_tiles
    }

    /// Evaluate only tiles transitively dependent on changed runtime traits.
    /// Call `evaluate` again when the external MenuEnvironment itself changes.
    pub fn evaluate_incremental(&mut self, environment: &dyn MenuEnvironment) -> &[EvaluatedTile] {
        if !self.evaluation_initialized {
            return self.evaluate(environment);
        }
        self.evaluate_dirty(environment);
        &self.output_tiles
    }
    pub fn evaluated_tiles(&self) -> &[EvaluatedTile] {
        &self.output_tiles
    }
    pub fn last_evaluated_indices(&self) -> &[usize] {
        &self.affected_indices
    }
    pub fn last_evaluated_tile_count(&self) -> usize {
        self.last_evaluated_tile_count
    }

    fn evaluate_dirty(&mut self, environment: &dyn MenuEnvironment) {
        self.affected_indices.clear();
        self.affected_tiles.fill(false);
        self.last_evaluated_tile_count = 0;
        for index in 0..self.dirty_tiles.len() {
            if !self.dirty_tiles[index] {
                continue;
            }
            self.dirty_tiles[index] = false;
            let changed = self.runtime_values[index].iter().any(|(name, value)| {
                trait_map_value(&self.current_values[index], name) != Some(value)
            });
            if changed {
                self.affected_tiles[index] = true;
                self.affected_indices.push(index);
            }
        }
        if self.affected_indices.is_empty() {
            return;
        }

        // c-287: change-driven worklist. A tile is (re)evaluated only when a tile it
        // reads changed; the old static closure re-evaluated 105/125 start-menu tiles
        // for one highlight move. Seeds are the tiles whose runtime traits changed.
        let mut pending = std::mem::take(&mut self.affected_tiles);
        let mut touched = vec![false; pending.len()];
        let seeds = std::mem::take(&mut self.affected_indices);
        for &index in &seeds {
            pending[index] = true;
        }
        self.random_cache.clear();
        let pass_budget = MAX_FIXED_POINT_PASSES;
        let mut converged = false;
        let mut passes = 0usize;
        let mut work: Vec<usize> = Vec::new();
        for pass in 0..pass_budget {
            work.clear();
            work.extend((0..pending.len()).filter(|&i| pending[i]));
            if work.is_empty() {
                converged = true;
                break;
            }
            passes = pass + 1;
            self.pass_warnings.clear();
            for index in work.iter().copied() {
                pending[index] = false;
                touched[index] = true;
                // Re-seed: XML base values plus runtime overrides, then evaluate sources.
                sync_value_map(&mut self.next_values[index], &self.current_values[index]);
                for trait_name in self.tiles[index].source_traits.keys() {
                    if let Some(base) = trait_map_value(&self.base_values[index], trait_name) {
                        set_trait_map_ref(&mut self.next_values[index], trait_name, base);
                    } else {
                        self.next_values[index].retain(|key, _| !key.eq_ignore_ascii_case(trait_name));
                    }
                }
                for (name, value) in &self.runtime_values[index] {
                    set_trait_map_ref(&mut self.next_values[index], name, value);
                }
                {
                    let tiles = &self.tiles;
                    let runtime_values = &self.runtime_values;
                    let current_values = &self.current_values;
                    let next = &mut self.next_values[index];
                    for (trait_name, source) in &tiles[index].source_traits {
                        if runtime_values[index].contains_key(trait_name) {
                            continue;
                        }
                        let prior = trait_map_value(&self.base_values[index], trait_name).cloned();
                        let value = evaluate_trait_source(
                            source, prior, index, tiles, current_values,
                            self.main_root_index, self.globals_root_index,
                            self.screen_width, self.screen_height, environment,
                            &mut self.pass_warnings, &mut self.random_cache,
                        );
                        if let Some(value) = value {
                            set_trait_map_value(next, trait_name, value);
                        }
                    }
                    apply_text_size(&tiles[index], &runtime_values[index], next, environment);
                }
                if !trait_maps_equal(&self.current_values[index], &self.next_values[index]) {
                    std::mem::swap(&mut self.current_values[index], &mut self.next_values[index]);
                    pending[index] = true; // own traits may read each other
                    for dependent in self.dependents[index].iter().copied() {
                        pending[dependent] = true;
                    }
                }
            }
        }
        self.affected_tiles = pending;
        self.affected_tiles.fill(false);
        self.affected_indices = seeds;
        self.affected_indices.clear();
        self.affected_indices.extend((0..touched.len()).filter(|&i| touched[i]));
        self.last_evaluated_tile_count = self.affected_indices.len();

        self.warnings.truncate(self.load_warnings.len());
        for warning in self.pass_warnings.drain(..) {
            if !self.warnings.iter().any(|existing| existing == &warning) {
                self.warnings.push(warning);
            }
        }
        if !converged {
            self.warnings.push(format!(
                "incremental trait evaluation did not reach a fixed point after {passes} passes (budget {pass_budget}); cyclic or externally varying references may remain unresolved"
            ));
        }
        self.passes = passes;
        self.converged = converged;

        for index in self.affected_indices.iter().copied() {
            if index < self.main_tile_count {
                let values = &self.current_values[index];
                let output = &mut self.output_tiles[index];
                update_option_value(&mut output.x, values.get("x"));
                update_option_value(&mut output.y, values.get("y"));
                update_option_value(&mut output.width, values.get("width"));
                update_option_value(&mut output.height, values.get("height"));
                update_option_value(&mut output.visible, values.get("visible"));
                update_option_value(&mut output.alpha, values.get("alpha"));
                update_option_value(&mut output.depth, values.get("depth"));
                update_option_value(&mut output.filename, values.get("filename"));
                update_option_value(&mut output.string, values.get("string"));
                sync_value_map(&mut output.traits, values);
            }
            self.affected_tiles[index] = false;
        }
    }

    /// Warnings from the most recent evaluation (or load, before evaluation).
    pub fn warnings(&self) -> &[String] { &self.warnings }

    /// Number of fixed-point passes used by the most recent evaluation.
    pub fn passes(&self) -> usize { self.passes }
    /// Whether the most recent evaluation reached a stable value map.
    pub fn converged(&self) -> bool { self.converged }

    pub fn into_evaluation(self) -> MenuEvaluation {
        MenuEvaluation {
            source_path: self.source_path,
            screen_width: self.screen_width,
            screen_height: self.screen_height,
            passes: self.passes,
            converged: self.converged,
            tiles: self.output_tiles,
            warnings: self.warnings,
        }
    }
}

/// Evaluate one menu, recursively included prefabs, and supplied template calls.
///
/// `read_file` is normally `|p| archives.read(p)` and must apply the owner's
/// loose/mod overlay precedence. The function additionally reads
/// `menus\\globals.xml` when available. It does not evaluate arbitrary XML
/// scripts or invoke NVSE commands.
pub fn evaluate_menu<F>(
    menu_path: &str,
    screen_width: f64,
    screen_height: f64,
    read_file: F,
    environment: &dyn MenuEnvironment,
) -> Result<MenuEvaluation, String>
where
    F: FnMut(&str) -> Option<(Vec<u8>, String)>,
{
    let mut instance = MenuInstance::load(menu_path, screen_width, screen_height, read_file, environment)?;
    instance.evaluate(environment);
    Ok(instance.into_evaluation())
}

/// Convenience entry point using the requested baseline 960x544 screen.
pub fn evaluate_menu_960x544<F>(
    menu_path: &str,
    read_file: F,
    environment: &dyn MenuEnvironment,
) -> Result<MenuEvaluation, String>
where
    F: FnMut(&str) -> Option<(Vec<u8>, String)>,
{
    evaluate_menu(menu_path, DEFAULT_SCREEN_WIDTH, DEFAULT_SCREEN_HEIGHT, read_file, environment)
}

/// Convenience wrapper for the `menu-eval <menu-path>` baker subcommand.
pub fn run_menu_eval<F>(
    menu_path: &str,
    read_file: F,
    environment: &dyn MenuEnvironment,
) -> Result<String, String>
where
    F: FnMut(&str) -> Option<(Vec<u8>, String)>,
{
    let result = evaluate_menu_960x544(menu_path, read_file, environment)?;
    Ok(format_evaluation(&result))
}
// Repeated HUD meter updates use ordinary component paths and existing trait
// keys. Keep those reads/writes allocation-free; paths containing `.` or `..`
// retain the fully normalized fallback below.
fn set_trait_map_value(map: &mut BTreeMap<String, MenuValue>, name: &str, value: MenuValue) -> bool {
    if let Some((_, current)) = map.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
        if *current == value {
            return false;
        }
        match (current, value) {
            (MenuValue::Number(current), MenuValue::Number(next)) => *current = next,
            (MenuValue::Text(current), MenuValue::Text(next)) => current.clone_from(&next),
            (current, next) => *current = next,
        }
    } else {
        map.insert(name.to_ascii_lowercase(), value);
    }
    true
}
fn set_trait_map_text(map: &mut BTreeMap<String, MenuValue>, name: &str, value: &str) -> bool {
    if let Some((_, current)) = map.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
        if let MenuValue::Text(current) = current {
            if current == value { return false; }
            current.clear();
            current.push_str(value);
        } else {
            *current = MenuValue::Text(value.to_owned());
        }
    } else {
        map.insert(name.to_ascii_lowercase(), MenuValue::Text(value.to_owned()));
    }
    true
}
fn set_trait_map_ref(map: &mut BTreeMap<String, MenuValue>, name: &str, value: &MenuValue) {
    if let Some((_, current)) = map.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
        update_menu_value(current, value);
    } else {
        map.insert(name.to_ascii_lowercase(), value.clone());
    }
}
fn update_menu_value(target: &mut MenuValue, source: &MenuValue) {
    match (target, source) {
        (MenuValue::Number(target), MenuValue::Number(source)) => *target = *source,
        (MenuValue::Text(target), MenuValue::Text(source)) => target.clone_from(source),
        (target, source) => *target = source.clone(),
    }
}
fn update_option_value(target: &mut Option<MenuValue>, source: Option<&MenuValue>) {
    match source {
        Some(source) => match target {
            Some(target) => update_menu_value(target, source),
            None => *target = Some(source.clone()),
        },
        None => *target = None,
    }
}
fn sync_value_map(target: &mut BTreeMap<String, MenuValue>, source: &BTreeMap<String, MenuValue>) {
    target.retain(|key, _| source.contains_key(key));
    for (key, value) in source {
        if let Some(existing) = target.get_mut(key) {
            update_menu_value(existing, value);
        } else {
            target.insert(key.clone(), value.clone());
        }
    }
}
fn trait_maps_equal(left: &BTreeMap<String, MenuValue>, right: &BTreeMap<String, MenuValue>) -> bool {
    left.len() == right.len() && left.iter().all(|(key, value)| right.get(key) == Some(value))
}
fn trait_map_value<'a>(map: &'a BTreeMap<String, MenuValue>, name: &str) -> Option<&'a MenuValue> {
    map.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value)
}
/// Key equal for exactly the paths `paths_equal` treats as equal when neither has a `.`/`..` part (None then: callers fall back to the linear compare).
fn canonical_tile_path(path: &str) -> Option<String> {
    if path.split(|ch| ch == '/' || ch == '\\').any(|part| part == "." || part == "..") { return None; }
    let trimmed = path.trim_start_matches(|ch| ch == '/' || ch == '\\');
    let stripped = match trimmed.find(|ch| ch == '/' || ch == '\\') {
        Some(sep) if trimmed[..sep].eq_ignore_ascii_case("data")
            && trimmed[sep + 1..].split(|ch| ch == '/' || ch == '\\').any(|part| !part.is_empty()) => &trimmed[sep + 1..],
        _ => trimmed,
    };
    let mut key = String::with_capacity(stripped.len());
    for part in stripped.split(|ch| ch == '/' || ch == '\\').filter(|part| !part.is_empty()) {
        if !key.is_empty() { key.push('/'); }
        key.extend(part.chars().map(|ch| ch.to_ascii_lowercase()));
    }
    Some(key)
}
fn paths_equal(left: &str, right: &str) -> bool {
    let has_dot_component = |path: &str| {
        path.split(|ch| ch == '/' || ch == '\\').any(|part| part == "." || part == "..")
    };
    if has_dot_component(left) || has_dot_component(right) {
        return normalize_path(left) == normalize_path(right);
    }
    fn strip_data_prefix(path: &str) -> &str {
        let path = path.trim_start_matches(|ch| ch == '/' || ch == '\\');
        let Some(separator) = path.find(|ch| ch == '/' || ch == '\\') else { return path; };
        let rest = &path[separator + 1..];
        if path[..separator].eq_ignore_ascii_case("data")
            && rest.split(|ch| ch == '/' || ch == '\\').any(|part| !part.is_empty())
        {
            rest
        } else {
            path
        }
    }
    fn parts(path: &str) -> impl Iterator<Item = &str> {
        path.split(|ch| ch == '/' || ch == '\\').filter(|part| !part.is_empty())
    }
    let mut left_parts = parts(strip_data_prefix(left));
    let mut right_parts = parts(strip_data_prefix(right));
    loop {
        match (left_parts.next(), right_parts.next()) {
            (Some(a), Some(b)) if a.eq_ignore_ascii_case(b) => {}
            (None, None) => return true,
            _ => return false,
        }
    }
}
fn normalize_path(path: &str) -> String {
    let normalized = path.replace('/', "\\");
    let mut parts: Vec<&str> = Vec::new();
    for part in normalized.split('\\') {
        match part {
            "" | "." => {}
            ".." => { parts.pop(); }
            value => parts.push(value),
        }
    }
    let joined = parts.join("\\").to_ascii_lowercase();
    if let Some(rest) = joined.strip_prefix("data\\") { rest.to_owned() } else { joined }
}

fn include_candidates(current: &str, include: &str) -> Vec<String> {
    let raw = include.replace('/', "\\");
    let normalized_raw = normalize_path(&raw);
    if normalized_raw.starts_with("menus\\") { return vec![normalized_raw]; }
    let parent = current.rsplit_once('\\').map(|(p, _)| p).unwrap_or("menus");
    let mut candidates = Vec::new();
    for candidate in [
        format!("{parent}\\{raw}"),
        format!("menus\\{raw}"),
        format!("menus\\prefabs\\{raw}"),
    ] {
        let candidate = normalize_path(&candidate);
        if !candidates.contains(&candidate) { candidates.push(candidate); }
    }
    candidates
}

fn load_expanded_root<F>(
    path: &str,
    read_file: &mut F,
    warnings: &mut Vec<String>,
    stack: &mut Vec<String>,
    depth: usize,
) -> Result<Option<XmlNode>, String>
where
    F: FnMut(&str) -> Option<(Vec<u8>, String)>,
{
    if depth >= MAX_INCLUDE_DEPTH {
        warnings.push(format!("include depth limit reached at {path}"));
        return Ok(None);
    }
    if stack.iter().any(|entry| entry == path) {
        warnings.push(format!("include cycle ignored: {} -> {path}", stack.join(" -> ")));
        return Ok(None);
    }
    let Some((bytes, source)) = read_file(path) else { return Ok(None); };
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| format!("menu XML {path} from {source} is not UTF-8: {e}"))?;
    let (repaired, repairs) = repair_mismatched_end_tags(&repair_unclosed_start_tags(text));
    for repair in repairs { warnings.push(format!("{path}: {repair}")); }
    // Protect the two boolean entities so the evaluator is explicitly tied
    // to the documented XML values (true=1, false=0).
    let protected = protect_boolean_entities(&repaired);
    let mut document = menus::parse_document(&protected)
        .map_err(|e| {
            // c-120: show the markup around the error (menu XML is UI markup, not game text)
            let a = e.offset.saturating_sub(300).min(protected.len());
            let b = (e.offset + 200).min(protected.len());
            let ctx = protected.get(a..b).unwrap_or("");
            format!("menu XML parse failed for {path}: {e}\n--- context bytes {a}..{b} ---\n{ctx}\n---")
        })?;
    replace_boolean_sentinels(&mut document.root);
    for entity in document.unresolved_entities.iter() {
        if entity != TRUE_ENTITY_SENTINEL
            && entity != FALSE_ENTITY_SENTINEL
            && !entity.starts_with("-s")
        {
            warnings.push(format!(
                "{path}: unresolved XML entity '&{entity};' (not a built-in shortcut or internal DTD entity)"
            ));
        }
    }

    stack.push(path.to_owned());
    expand_includes_in_node(&mut document.root, path, read_file, warnings, stack, depth)?;
    stack.pop();
    Ok(Some(document.root))
}

fn protect_boolean_entities(input: &str) -> String {
    let mut out = input.replace("&true;", "&__fnv_menu_true_1__;");
    out = out.replace("&TRUE;", "&__fnv_menu_true_1__;");
    out = out.replace("&false;", "&__fnv_menu_false_0__;");
    out.replace("&FALSE;", "&__fnv_menu_false_0__;")
}

fn replace_boolean_sentinels(node: &mut XmlNode) {
    for (_, value) in &mut node.attributes {
        *value = value
            .replace(&format!("&{TRUE_ENTITY_SENTINEL};"), "1")
            .replace(&format!("&{FALSE_ENTITY_SENTINEL};"), "0");
    }
    node.text = node.text
        .replace(&format!("&{TRUE_ENTITY_SENTINEL};"), "1")
        .replace(&format!("&{FALSE_ENTITY_SENTINEL};"), "0");
    for child in &mut node.children { replace_boolean_sentinels(child); }
}

fn expand_includes_in_node<F>(
    node: &mut XmlNode,
    current_path: &str,
    read_file: &mut F,
    warnings: &mut Vec<String>,
    stack: &mut Vec<String>,
    depth: usize,
) -> Result<(), String>
where
    F: FnMut(&str) -> Option<(Vec<u8>, String)>,
{
    let old = std::mem::take(&mut node.children);
    let mut expanded = Vec::new();
    for mut child in old {
        if child.name.eq_ignore_ascii_case("include") {
            let Some(src) = child.attribute("src") else {
                warnings.push(format!("{current_path}: <include> missing src attribute"));
                continue;
            };
            let mut included = None;
            let mut tried = Vec::new();
            for candidate in include_candidates(current_path, src) {
                tried.push(candidate.clone());
                if let Some(root) = load_expanded_root(&candidate, read_file, warnings, stack, depth + 1)? {
                    included = Some(root);
                    break;
                }
            }
            if let Some(root) = included {
                // GECK's include imports the included file's traits into the
                // tile that contains the include. A menu/root document is
                // therefore flattened to its direct children here.
                expanded.extend(root.children);
            } else {
                warnings.push(format!("{current_path}: unresolved include '{src}' (tried {})", tried.join(", ")));
            }
        } else {
            expand_includes_in_node(&mut child, current_path, read_file, warnings, stack, depth)?;
            expanded.push(child);
        }
    }
    node.children = expanded;
    Ok(())
}

/// Make the base parser tolerant of malformed end tags in shipped menu XML.
/// When an end tag matches an ancestor, intervening open elements are closed
/// synthetically and a warning is recorded. An end tag with no open match is
/// ignored with a warning. Remaining elements are closed at end of input.
fn repair_mismatched_end_tags(input: &str) -> (String, Vec<String>) {
    let bytes = input.as_bytes();
    let mut output = String::with_capacity(input.len() + 64);
    let mut warnings = Vec::new();
    let mut stack: Vec<String> = Vec::new();
    let mut p = 0usize;
    while p < bytes.len() {
        if bytes[p] != b'<' {
            let start = p;
            while p < bytes.len() && bytes[p] != b'<' { p += 1; }
            output.push_str(&input[start..p]);
            continue;
        }
        if bytes[p..].starts_with(b"<!--") {
            let start = p;
            p += 4;
            if let Some(rel) = find_bytes(&bytes[p..], b"-->") { p += rel + 3; } else { p = bytes.len(); }
            output.push_str(&input[start..p]);
            continue;
        }
        if bytes[p..].starts_with(b"<![CDATA[") {
            let start = p;
            p += 9;
            if let Some(rel) = find_bytes(&bytes[p..], b"]]>") { p += rel + 3; } else { p = bytes.len(); }
            output.push_str(&input[start..p]);
            continue;
        }
        if bytes[p..].starts_with(b"<?") {
            let start = p;
            p += 2;
            if let Some(rel) = find_bytes(&bytes[p..], b"?>") { p += rel + 2; } else { p = bytes.len(); }
            output.push_str(&input[start..p]);
            continue;
        }
        if bytes[p..].starts_with(b"<!") {
            let start = p;
            p = scan_markup_end(bytes, p);
            output.push_str(&input[start..p]);
            continue;
        }
        let start = p;
        let end = scan_markup_end(bytes, p);
        if end <= p { output.push('<'); p += 1; continue; }
        let tag = &input[start..end];
        if tag.starts_with("</") {
            let name = tag[2..tag.len().saturating_sub(1)].trim().split_whitespace().next().unwrap_or("");
            if let Some(position) = stack.iter().rposition(|open| open == name) {
                while stack.len() - 1 > position {
                    if let Some(orphan) = stack.pop() {
                        let _ = write!(output, "</{orphan}>");
                        warnings.push(format!("auto-closed <{orphan}> before </{name}>"));
                    }
                }
                stack.pop();
                output.push_str(tag);
            } else {
                warnings.push(format!("ignored unmatched closing tag </{name}>"));
            }
        } else {
            output.push_str(tag);
            if !tag.trim_end().ends_with("/>") {
                if let Some(name) = start_tag_name(tag) { stack.push(name); }
            }
        }
        p = end;
    }
    while let Some(name) = stack.pop() {
        let _ = write!(output, "</{name}>");
        warnings.push(format!("auto-closed unclosed <{name}> at end of file"));
    }
    (output, warnings)
}

fn scan_markup_end(bytes: &[u8], start: usize) -> usize {
    let mut quote = None;
    let mut p = start;
    while let Some(&b) = bytes.get(p) {
        if let Some(q) = quote {
            if b == q { quote = None; }
        } else {
            match b {
                b'\'' | b'"' => quote = Some(b),
                b'>' => return p + 1,
                _ => {}
            }
        }
        p += 1;
    }
    bytes.len()
}

fn start_tag_name(tag: &str) -> Option<String> {
    let inner = tag.strip_prefix('<')?;
    let name: String = inner.chars().take_while(|c| !c.is_whitespace() && *c != '/' && *c != '>').collect();
    if name.is_empty() { None } else { Some(name) }
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn collect_templates(node: &XmlNode, templates: &mut BTreeMap<String, XmlNode>) {
    if node.name.eq_ignore_ascii_case("template") {
        if let Some(name) = node.attribute("name") {
            templates.insert(name.to_ascii_lowercase(), node.clone());
        }
    }
    for child in &node.children { collect_templates(child, templates); }
}

fn append_template_instance(root: &mut XmlNode, template: &XmlNode, instance: &TemplateInstance) -> bool {
    let target = instance.parent_path.trim_matches('\\').trim_matches('/');
    let path_parts: Vec<&str> = target.split(['/', '\\']).filter(|p| !p.is_empty()).collect();
    if path_parts.is_empty() { return false; }
    append_template_at_path(root, &path_parts, template, instance)
}

fn append_template_at_path(
    node: &mut XmlNode,
    remaining: &[&str],
    template: &XmlNode,
    instance: &TemplateInstance,
) -> bool {
    if remaining.is_empty() { return false; }
    let name_matches = node.attribute("name").is_some_and(|name| name.eq_ignore_ascii_case(remaining[0]));
    if name_matches {
        if remaining.len() == 1 {
            let mut prototypes: Vec<XmlNode> = template.children.iter().filter(|n| is_tile_tag(&n.name)).cloned().collect();
            if let Some(rename) = instance.tile_name.as_deref() {
                if let Some(first) = prototypes.first_mut() { set_attribute(first, "name", rename); }
            }
            node.children.extend(prototypes);
            return true;
        }
        for child in &mut node.children {
            if append_template_at_path(child, &remaining[1..], template, instance) { return true; }
        }
        return false;
    }
    // The full path usually begins with the root menu name. For callers that
    // provide a path relative to the root, permit the root to be implicit.
    for child in &mut node.children {
        if append_template_at_path(child, remaining, template, instance) { return true; }
    }
    false
}

fn set_attribute(node: &mut XmlNode, key: &str, value: &str) {
    if let Some((_, old)) = node.attributes.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
        *old = value.to_owned();
    } else {
        node.attributes.push((key.to_owned(), value.to_owned()));
    }
}

pub(crate) fn is_tile_tag(name: &str) -> bool { TILE_TAGS.iter().any(|tag| name.eq_ignore_ascii_case(tag)) }
pub(crate) fn is_operator_tag(name: &str) -> bool { OPERATOR_TAGS.iter().any(|tag| name.eq_ignore_ascii_case(tag)) }
pub(crate) fn canonical_operator(name: &str) -> &str {
    OPERATOR_TAGS.iter().copied().find(|tag| name.eq_ignore_ascii_case(tag)).unwrap_or(name)
}
fn flatten_tile_tree(node: &XmlNode, parent: Option<usize>, tiles: &mut Vec<Tile>) -> usize {
    let name = node.attribute("name").map(str::to_owned);
    let kind = node.name.to_ascii_lowercase();
    let index = tiles.len();
    let path = if let Some(parent_index) = parent {
        let parent_path = tiles[parent_index].path.clone();
        let segment = name.clone().unwrap_or_else(|| format!("{}[{index}]", kind));
        format!("{parent_path}/{segment}")
    } else {
        name.clone().unwrap_or_else(|| kind.clone())
    };
    let mut source_traits: BTreeMap<String, TraitSource> = BTreeMap::new();
    let mut children = Vec::new();
    tiles.push(Tile { name, kind, parent, children: Vec::new(), path, source_traits: BTreeMap::new() });
    for child in &node.children {
        if is_tile_tag(&child.name) {
            let child_index = flatten_tile_tree(child, Some(index), tiles);
            children.push(child_index);
        } else if child.name.eq_ignore_ascii_case("template") || child.name.eq_ignore_ascii_case("include") {
            // Normally removed by the expansion phases; ignore if still present.
        } else {
            let trait_name = child.name.to_ascii_lowercase();
            // GECK's XML schema states that when a tile has multiple traits
            // of the same name, the last property wins.
            source_traits.insert(trait_name, TraitSource { nodes: vec![child.clone()] });
        }
    }
    tiles[index].children = children;
    tiles[index].source_traits = source_traits;
    index
}

fn seed_values(tiles: &[Tile], environment: &dyn MenuEnvironment, warnings: &mut Vec<String>) -> Vec<BTreeMap<String, MenuValue>> {
    let mut all = Vec::with_capacity(tiles.len());
    for tile in tiles {
        let mut map = BTreeMap::new();
        for (name, source) in &tile.source_traits {
            let mut seed = None;
            for node in &source.nodes {
                let text = resolve_entities(node.text.trim(), environment, warnings);
                if !text.trim().is_empty() {
                    seed = Some(parse_value(&text));
                }
                if !node.children.is_empty() { break; }
            }
            if let Some(value) = seed { map.insert(name.clone(), value); }
        }
        all.push(map);
    }
    all
}

#[allow(clippy::too_many_arguments)]
fn evaluate_trait_source(
    source: &TraitSource,
    prior: Option<MenuValue>,
    current_tile: usize,
    tiles: &[Tile],
    values: &[BTreeMap<String, MenuValue>],
    main_root: usize,
    globals_root: Option<usize>,
    screen_width: f64,
    screen_height: f64,
    environment: &dyn MenuEnvironment,
    warnings: &mut Vec<String>,
    random_cache: &mut BTreeMap<(usize, usize), u32>,
) -> Option<MenuValue> {
    let mut current = prior;
    let mut previous_was_copy = false;
    for node in &source.nodes {
        let direct_text = resolve_entities(node.text.trim(), environment, warnings);
        if !direct_text.trim().is_empty() {
            current = Some(parse_value(&direct_text));
            previous_was_copy = false;
        }
        for operator in &node.children {
            if is_operator_tag(&operator.name) {
                let is_copy = operator.name.eq_ignore_ascii_case("copy");
                current = apply_operator(
                    canonical_operator(&operator.name), operator, current,
                    previous_was_copy,
                    current_tile, tiles, values, main_root, globals_root,
                    screen_width, screen_height, environment, warnings, random_cache,
                );
                previous_was_copy = is_copy;
            } else if is_tile_tag(&operator.name) {
                warnings.push(format!("nested tile <{}> inside trait <{}> ignored", operator.name, node.name));
                previous_was_copy = false;
            }
        }
    }
    current
}

#[allow(clippy::too_many_arguments)]
fn apply_operator(
    operator: &str,
    node: &XmlNode,
    current: Option<MenuValue>,
    previous_was_copy: bool,
    current_tile: usize,
    tiles: &[Tile],
    values: &[BTreeMap<String, MenuValue>],
    main_root: usize,
    globals_root: Option<usize>,
    screen_width: f64,
    screen_height: f64,
    environment: &dyn MenuEnvironment,
    warnings: &mut Vec<String>,
    random_cache: &mut BTreeMap<(usize, usize), u32>,
) -> Option<MenuValue> {
    let mut current = current;
    if matches!(operator, "abs" | "ceil" | "floor" | "round") {
        // These operators are normally empty. GECK documents an odd edge
        // case: nested content is added to the accumulated trait value before
        // the unary operation runs.
        let nested = if !node.text.trim().is_empty() || node.children.iter().any(|c| is_operator_tag(&c.name)) {
            eval_nested_expression(
                node, None, current_tile, tiles, values, main_root, globals_root,
                screen_width, screen_height, environment, warnings, random_cache,
            )
        } else { None };
        if let Some(extra) = nested {
            current = match (current, extra) {
                (Some(MenuValue::Number(a)), MenuValue::Number(b)) => Some(MenuValue::Number(a + b)),
                (Some(MenuValue::Text(a)), MenuValue::Text(b)) => Some(MenuValue::Text(format!("{a}{b}"))),
                (None, value) => Some(value),
                (Some(left), right) => match (left.as_number(), right.as_number()) {
                    (Some(a), Some(b)) => Some(MenuValue::Number(a + b)),
                    _ => Some(MenuValue::Text(format!("{}{}", left.as_text(), right.as_text()))),
                },
            };
        }
        let Some(number) = current.as_ref().and_then(MenuValue::as_number) else {
            warnings.push(format!("<{operator}> requires a numeric accumulated value"));
            return current;
        };
        let result = match operator { "abs" => number.abs(), "ceil" => number.ceil(), "floor" => number.floor(), _ => number.round() };
        return Some(MenuValue::Number(result));
    }

    if operator == "onlyif" || operator == "onlyifnot" {
        // Engine: the operand is the action's own value (a src/trait reference,
        // a literal, or a parenthesised nested expression that starts from 0).
        let condition = operator_operand(
            node, current_tile, tiles, values, main_root, globals_root,
            screen_width, screen_height, environment, warnings, random_cache,
        );
        let yes = condition.as_ref().is_some_and(MenuValue::is_true);
        let applies = (operator == "onlyif" && yes) || (operator == "onlyifnot" && !yes);
        // These are conditional directives, not boolean-producing operators:
        // when the nested condition passes, keep the accumulated trait value;
        // otherwise suppress it to the engine's false/zero value.
        return if applies { current } else { Some(MenuValue::Number(0.0)) };
    }

    if operator == "not" {
        let operand = operator_operand(node, current_tile, tiles, values, main_root, globals_root, screen_width, screen_height, environment, warnings, random_cache);
        let input = operand.or_else(|| current.clone());
        return Some(MenuValue::Number(if input.as_ref().is_some_and(MenuValue::is_true) { 0.0 } else { 1.0 }));
    }

    // Engine `Tile::GetUnderscoreValue`: a referenced user trait whose name ends
    // in '_' is read as that name followed by the running value rounded, e.g.
    // `<copy src="me()" trait="_Filename_"/>` after 0 reads `_Filename_0`.
    let underscore_node;
    let node = match (node.attribute("src"), node.attribute("trait")) {
        (Some(_), Some(trait_name)) if trait_name.len() > 1 && trait_name.ends_with('_') => {
            let number = current.as_ref().and_then(MenuValue::as_number).unwrap_or(0.0).round() as i64;
            let mut renamed = node.clone();
            set_attribute(&mut renamed, "trait", &format!("{trait_name}{number}"));
            underscore_node = renamed;
            &underscore_node
        }
        _ => node,
    };
    let operand = operator_operand(node, current_tile, tiles, values, main_root, globals_root, screen_width, screen_height, environment, warnings, random_cache);
    match operator {
        "copy" => {
            let Some(rhs) = operand else { return current; };
            // GECK documents a special two-copy form used to prefix a string
            // with a literal and append a second copied trait. Only the
            // immediately preceding copy participates in this concatenation.
            if previous_was_copy {
                if let Some(MenuValue::Text(prefix)) = current {
                    return Some(MenuValue::Text(format!("{prefix}{}", rhs.as_text())));
                }
            }
            Some(rhs)
        }
        "add" => {
            let rhs = operand?;
            match (current.unwrap_or(MenuValue::Number(0.0)), rhs) {
                (MenuValue::Text(a), MenuValue::Text(b)) => Some(MenuValue::Text(format!("{a}{b}"))),
                (a, b) => Some(MenuValue::Number(a.as_number()? + b.as_number()?)),
            }
        }
        "sub" | "mul" | "mult" | "div" | "mod" | "min" | "max" => {
            let left = current.unwrap_or(MenuValue::Number(0.0)).as_number()?;
            let right = operand?.as_number()?;
            let result = match operator {
                "sub" => left - right,
                "mul" | "mult" => left * right,
                "div" => left / right,
                "mod" => left % right,
                "min" => left.min(right),
                "max" => left.max(right),
                _ => unreachable!(),
            };
            Some(MenuValue::Number(result))
        }
        "rand" => {
            let Some(limit) = operand.and_then(|v| v.as_number()) else {
                warnings.push("<rand> requires a numeric upper bound".to_owned());
                return current;
            };
            if !limit.is_finite() || limit <= 0.0 || limit > u32::MAX as f64 {
                warnings.push(format!("<rand> upper bound {limit} is outside the supported positive u32 range"));
                return current;
            }
            let upper = limit.trunc() as u32;
            let key = (current_tile, node as *const XmlNode as usize);
            let sampled = if let Some(value) = random_cache.get(&key) {
                Some(*value)
            } else {
                match environment.random_integer(upper) {
                    Some(value) if value < upper => {
                        random_cache.insert(key, value);
                        Some(value)
                    }
                    Some(value) => {
                        warnings.push(format!("MenuEnvironment returned out-of-range <rand> value {value} for 0..{upper}"));
                        None
                    }
                    None => {
                        warnings.push("<rand> not evaluated because MenuEnvironment has no engine RNG".to_owned());
                        None
                    }
                }
            };
            sampled.map(|value| MenuValue::Number(f64::from(value))).or(current)
        }
        "and" | "or" => {
            let left = current.as_ref().is_some_and(MenuValue::is_true);
            let right = operand.as_ref().is_some_and(MenuValue::is_true);
            let result = if operator == "and" { left && right } else { left || right };
            Some(MenuValue::Number(if result { 1.0 } else { 0.0 }))
        }
        "eq" | "neq" | "lt" | "gt" | "lte" | "gte" => {
            let left = current?;
            let right = operand?;
            let comparison = compare_values(&left, &right, operator);
            Some(MenuValue::Number(if comparison { 1.0 } else { 0.0 }))
        }
        _ => {
            warnings.push(format!("unsupported menu operator <{operator}>"));
            current
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn eval_nested_expression(
    node: &XmlNode,
    initial: Option<MenuValue>,
    current_tile: usize,
    tiles: &[Tile],
    values: &[BTreeMap<String, MenuValue>],
    main_root: usize,
    globals_root: Option<usize>,
    screen_width: f64,
    screen_height: f64,
    environment: &dyn MenuEnvironment,
    warnings: &mut Vec<String>,
    random_cache: &mut BTreeMap<(usize, usize), u32>,
) -> Option<MenuValue> {
    let mut current = initial;
    let mut previous_was_copy = false;
    let direct = resolve_entities(node.text.trim(), environment, warnings);
    if !direct.trim().is_empty() { current = Some(parse_value(&direct)); }
    for child in &node.children {
        if is_operator_tag(&child.name) {
            let is_copy = child.name.eq_ignore_ascii_case("copy");
            current = apply_operator(
                canonical_operator(&child.name), child, current, previous_was_copy, current_tile, tiles, values,
                main_root, globals_root, screen_width, screen_height, environment, warnings, random_cache,
            );
            previous_was_copy = is_copy;
        }
    }
    current
}

#[allow(clippy::too_many_arguments)]
fn operator_operand(
    node: &XmlNode,
    current_tile: usize,
    tiles: &[Tile],
    values: &[BTreeMap<String, MenuValue>],
    main_root: usize,
    globals_root: Option<usize>,
    screen_width: f64,
    screen_height: f64,
    environment: &dyn MenuEnvironment,
    warnings: &mut Vec<String>,
    random_cache: &mut BTreeMap<(usize, usize), u32>,
) -> Option<MenuValue> {
    if let (Some(src), Some(trait_name)) = (node.attribute("src"), node.attribute("trait")) {
        let resolved = resolve_source(src, current_tile, tiles, main_root, globals_root);
        return match resolved {
            Some(SourceRef::Tile(index)) => {
                let value = values.get(index).and_then(|m| trait_map_value(m, trait_name)).cloned().or_else(|| {
                    default_tile_trait(tiles.get(index)?, trait_name)
                });
                if value.is_none() {
                    warnings.push(format!("src '{}' has no evaluated trait '{}'", src, trait_name));
                }
                value
            }
            Some(SourceRef::Screen) => {
                let value = screen_value(trait_name, screen_width, screen_height, environment);
                if value.is_none() { warnings.push(format!("screen() has no trait '{}'", trait_name)); }
                value
            }
            Some(SourceRef::Io) => {
                // io() is the menu's own root tile, whose traits the engine code
                // writes (e.g. InventoryMenu `_KeyringOpen`); the environment may
                // supply live values first (c-269).
                let value = environment.io_trait(trait_name)
                    .or_else(|| values.get(main_root).and_then(|m| trait_map_value(m, trait_name)).cloned());
                if value.is_none() { warnings.push(format!("io() has no runtime trait '{}'", trait_name)); }
                value
            }
            Some(SourceRef::Globals) => {
                let value = globals_root.and_then(|i| values.get(i)).and_then(|m| trait_map_value(m, trait_name).cloned());
                if value.is_none() { warnings.push(format!("globals has no evaluated trait '{}'", trait_name)); }
                value
            }
            None => {
                if let Some(value) = environment.named_menu_trait(src, trait_name) {
                    Some(value)
                } else {
                    warnings.push(format!("unresolved src reference '{}' trait '{}'", src, trait_name));
                    None
                }
            }
        };
    }
    let text = resolve_entities(node.text.trim(), environment, warnings);
    if !text.trim().is_empty() { return Some(parse_value(&text)); }
    if node.children.iter().any(|child| is_operator_tag(&child.name)) {
        return eval_nested_expression(node, None, current_tile, tiles, values, main_root, globals_root, screen_width, screen_height, environment, warnings, random_cache);
    }
    None
}
/// Return documented engine defaults only when the referenced tile has no
/// explicit/evaluated value. GECK's XML reference documents absent size and
/// position traits as zero, mouseover as zero without focus, and text font 1.
fn default_tile_trait(tile: &Tile, trait_name: &str) -> Option<MenuValue> {
    if ["x", "y", "width", "height", "mouseover"].iter().any(|name| trait_name.eq_ignore_ascii_case(name)) {
        return Some(MenuValue::Number(0.0));
    }
    if trait_name.eq_ignore_ascii_case("font") && tile.kind.eq_ignore_ascii_case("text") {
        return Some(MenuValue::Number(1.0));
    }
    None
}
pub(crate) fn resolve_source(
    source: &str,
    current: usize,
    tiles: &[Tile],
    main_root: usize,
    globals_root: Option<usize>,
) -> Option<SourceRef> {
    let src = source.trim();
    if src.eq_ignore_ascii_case("screen") || src.eq_ignore_ascii_case("screen()") { return Some(SourceRef::Screen); }
    if src.eq_ignore_ascii_case("io") || src.eq_ignore_ascii_case("io()") { return Some(SourceRef::Io); }
    if src.eq_ignore_ascii_case("globals") || src.eq_ignore_ascii_case("globals()") { return Some(SourceRef::Globals); }
    let (function, argument) = parse_source_function(src);
    if function.eq_ignore_ascii_case("me") {
        return Some(SourceRef::Tile(current));
    } else if function.eq_ignore_ascii_case("parent") {
            let mut ancestor = tiles.get(current)?.parent;
            if let Some(wanted) = argument {
                while let Some(index) = ancestor {
                    if tiles[index].name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(wanted)) {
                        return Some(SourceRef::Tile(index));
                    }
                    ancestor = tiles[index].parent;
                }
                return None;
            }
            return ancestor.map(SourceRef::Tile);
    } else if function.eq_ignore_ascii_case("grandparent") {
            let parent = tiles.get(current)?.parent?;
            return tiles.get(parent)?.parent.map(SourceRef::Tile);
    } else if function.eq_ignore_ascii_case("child") {
            // GECK documents child(name) as a descendant search (children,
            // grandchildren and below); the last matching descendant wins.
            // The no-name form is documented as dependent on the engine's
            // latest-container state, which this static evaluator cannot see.
            let wanted = argument?;
            let mut found = None;
            for index in 0..tiles.len() {
                if index == current { continue; }
                let mut ancestor = tiles[index].parent;
                let mut belongs = false;
                while let Some(parent) = ancestor {
                    if parent == current { belongs = true; break; }
                    ancestor = tiles[parent].parent;
                }
                if belongs && tiles[index].name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(wanted)) {
                    found = Some(index);
                }
            }
            return found.map(SourceRef::Tile);
    } else if function.eq_ignore_ascii_case("sibling") {
            let tile = tiles.get(current)?;
            let parent = tile.parent?;
            let siblings = &tiles[parent].children;
            let position = siblings.iter().position(|i| *i == current)?;
            // Resolve named siblings on either side. For the unnamed form,
            // preserve the historical nearest-previous preference, then use
            // the nearest following sibling when there is no previous one.
            for distance in 1..siblings.len() {
                if position >= distance {
                    let index = siblings[position - distance];
                    if argument.map_or(true, |wanted| tiles[index].name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(wanted))) {
                        return Some(SourceRef::Tile(index));
                    }
                }
                if position + distance < siblings.len() {
                    let index = siblings[position + distance];
                    if argument.map_or(true, |wanted| tiles[index].name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(wanted))) {
                        return Some(SourceRef::Tile(index));
                    }
                }
            }
            return None;
    }
    if src.eq_ignore_ascii_case("hudmainmenu") {
        let root_name = tiles.get(main_root)?.name.as_deref().unwrap_or("");
        if root_name.eq_ignore_ascii_case("HUDMainMenu") { return Some(SourceRef::Tile(main_root)); }
    }
    if let Some(index) = tiles.iter().position(|tile| tile.name.as_deref().is_some_and(|name| name.eq_ignore_ascii_case(src))) {
        return Some(SourceRef::Tile(index));
    }
    if src.get(..7).is_some_and(|prefix| prefix.eq_ignore_ascii_case("globals")) && globals_root.is_some() { return Some(SourceRef::Globals); }
    None
}
fn collect_node_dependencies(
    node: &XmlNode,
    current: usize,
    tiles: &[Tile],
    main_root: usize,
    globals_root: Option<usize>,
    sources: &mut Vec<usize>,
) {
    if let (Some(source), Some(_trait_name)) = (node.attribute("src"), node.attribute("trait")) {
        match resolve_source(source, current, tiles, main_root, globals_root) {
            Some(SourceRef::Tile(index)) => sources.push(index),
            Some(SourceRef::Globals) => {
                if let Some(index) = globals_root { sources.push(index); }
            }
            Some(SourceRef::Io) => sources.push(main_root),
            Some(SourceRef::Screen) | None => {}
        }
    }
    for child in &node.children {
        collect_node_dependencies(child, current, tiles, main_root, globals_root, sources);
    }
}
fn build_tile_dependents(
    tiles: &[Tile],
    main_root: usize,
    globals_root: Option<usize>,
) -> Vec<Vec<usize>> {
    let mut dependents = vec![Vec::new(); tiles.len()];
    for (dependent, tile) in tiles.iter().enumerate() {
        let mut sources = Vec::new();
        for source in tile.source_traits.values() {
            for node in &source.nodes {
                collect_node_dependencies(node, dependent, tiles, main_root, globals_root, &mut sources);
            }
        }
        sources.sort_unstable();
        sources.dedup();
        for source in sources {
            if source != dependent && source < dependents.len() {
                dependents[source].push(dependent);
            }
        }
    }
    dependents
}
fn parse_source_function(source: &str) -> (&str, Option<&str>) {
    if let Some(open) = source.find('(') {
        if let Some(close) = source.rfind(')') {
            if close > open {
                let arg = source[open + 1..close].trim();
                return (source[..open].trim(), if arg.is_empty() { None } else { Some(arg) });
            }
        }
    }
    (source.trim(), None)
}
fn references_globals_source(node: &XmlNode) -> bool {
    let references_globals = node.attribute("src").is_some_and(|source| {
        let (function, argument) = parse_source_function(source);
        argument.is_none() && function.eq_ignore_ascii_case("globals")
    });
    references_globals || node.children.iter().any(references_globals_source)
}
pub(crate) fn screen_value(name: &str, width: f64, height: f64, environment: &dyn MenuEnvironment) -> Option<MenuValue> {
    if name.eq_ignore_ascii_case("width") || name.eq_ignore_ascii_case("screenwidth") {
        Some(MenuValue::Number(width))
    } else if name.eq_ignore_ascii_case("height") || name.eq_ignore_ascii_case("screenheight") {
        Some(MenuValue::Number(height))
    } else if name.eq_ignore_ascii_case("cropx") || name.eq_ignore_ascii_case("cropy") {
        // c-225: screen() cropx/cropy = the safe-zone margins (Fallout_default.ini [Interface] iSafeZoneX/Y and the
        // ...Wide variants, all 15). Missing, they left DialogMenu's y expressions empty and the menu stuck at the top.
        environment.screen_trait(name).or(Some(MenuValue::Number(DEFAULT_SAFE_ZONE)))
    } else if name.eq_ignore_ascii_case("resolutionconverter") {
        // The Vita render target is 960x544; screen() is expressed in the 960-unit UI space.
        // One physical pixel therefore occupies screen-height / 544 UI units.
        // c-274 CHOICE (owner): the engine's 960/height gives 2-pixel lines, which read
        // heavy on the 544-line panel; owner: single-pixel borders → factor 0.5.
        environment.screen_trait(name).or(Some(MenuValue::Number(height / DEFAULT_SCREEN_HEIGHT * LINE_PIXEL_FACTOR)))
    } else {
        environment.screen_trait(name)
    }
}
/// Fallout_default.ini [Interface] iSafeZoneX = iSafeZoneY = iSafeZoneXWide = iSafeZoneYWide = 15.
const DEFAULT_SAFE_ZONE: f64 = 15.0;
/// c-274 knob: UI line thickness relative to the engine's 2 px (0.75 → 1.5 px).
const LINE_PIXEL_FACTOR: f64 = 0.5;

pub(crate) fn compare_values(left: &MenuValue, right: &MenuValue, op: &str) -> bool {
    match (left.as_number(), right.as_number()) {
        (Some(a), Some(b)) => match op {
            "eq" => a == b, "neq" => a != b, "lt" => a < b, "gt" => a > b, "lte" => a <= b, "gte" => a >= b, _ => false,
        },
        _ => {
            let (a, b) = (left.as_text(), right.as_text());
            match op {
                "eq" => a == b, "neq" => a != b, "lt" => a < b, "gt" => a > b, "lte" => a <= b, "gte" => a >= b, _ => false,
            }
        }
    }
}

pub(crate) fn parse_value(input: &str) -> MenuValue {
    let trimmed = input.trim();
    if let Ok(value) = trimmed.parse::<f64>() { MenuValue::Number(value) }
    else { MenuValue::Text(trimmed.to_owned()) }
}

pub(crate) fn resolve_entities<'a>(input: &'a str, environment: &dyn MenuEnvironment, warnings: &mut Vec<String>) -> Cow<'a, str> {
    let bytes = input.as_bytes();
    if !bytes.contains(&b'&') {
        return Cow::Borrowed(input);
    }
    let mut output = String::with_capacity(input.len());
    let mut p = 0usize;
    while p < bytes.len() {
        if bytes[p] != b'&' {
            let start = p;
            while p < bytes.len() && bytes[p] != b'&' { p += 1; }
            output.push_str(&input[start..p]);
            continue;
        }
        let Some(relative) = bytes[p + 1..].iter().position(|b| *b == b';') else {
            output.push('&'); p += 1; continue;
        };
        let end = p + 1 + relative;
        let entity = &input[p + 1..end];
        if entity.starts_with("-s") {
            if let Some(value) = environment.resolve_game_string(entity) {
                output.push_str(&value);
            } else {
                warnings.push(format!("unresolved string entity '&{entity};' (provide it through MenuEnvironment::resolve_game_string)"));
                output.push_str(&input[p..end + 1]);
            }
        } else {
            // Most documented hardcoded shortcuts have already been decoded
            // by menus::parse_document; this path preserves unresolved tokens.
            output.push_str(&input[p..end + 1]);
        }
        p = end + 1;
    }
    Cow::Owned(output)
}
fn values_equal(a: &[BTreeMap<String, MenuValue>], b: &[BTreeMap<String, MenuValue>]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(left, right)| left == right)
}

/// Format the evaluated tile list for the `menu-eval` baker subcommand.
pub fn format_evaluation(result: &MenuEvaluation) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "Menu: {} ({}x{})", result.source_path, result.screen_width, result.screen_height);
    let _ = writeln!(out, "Tiles: {} | fixed-point passes: {} | converged: {}", result.tiles.len(), result.passes, result.converged);
    let _ = writeln!(out, "PATH | KIND | X | Y | WIDTH | HEIGHT | VISIBLE | ALPHA | DEPTH | FILENAME | STRING");
    for tile in &result.tiles {
        let _ = writeln!(out, "{} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {}",
            tile.path, tile.kind, show_value(&tile.x), show_value(&tile.y), show_value(&tile.width),
            show_value(&tile.height), show_value(&tile.visible), show_value(&tile.alpha),
            show_value(&tile.depth), show_value(&tile.filename), show_value(&tile.string));
    }
    if !result.warnings.is_empty() {
        let _ = writeln!(out, "\nWarnings:");
        for warning in &result.warnings { let _ = writeln!(out, "- {warning}"); }
    }
    out
}

fn show_value(value: &Option<MenuValue>) -> String {
    value.as_ref().map(MenuValue::as_text).unwrap_or_else(|| "-".to_owned())
}

/*
HUD CHILD-TREE INVESTIGATION NOTES (no runtime assumption is encoded here)

- The main HUD XML includes `HUDTemplates.xml`, and that shared file is reported
  to hold many HUD elements as templates. Verified (source) as a community
  documentation of the vanilla menu relationship; see the NMA HUD XML example
  and the Nexus HUD discussion:
  https://www.nma-fallout.com/threads/minimal-ui-mod-revelation-thread.185049/page-4
  https://forums.nexusmods.com/topic/8856303-amm-counter-in-the-hud-xml/
- `template_justify_right_text` is an actual template definition, and the
  `justify_right_text:1` element is reported under
  `HUDMainMenu\ActionPoints`. Verified (source) for the template name and
  reported parent/path; the exact vanilla engine invocation that creates each
  instance is not identified in those sources.
- `HUDMainMenu\HitPoints\compass_window` is a reported live path. The same
  discussion states that the compass is contained in the HitPoints block and
  directs readers to `main\hud_main_menu.xml` plus `prefabs\hudtemplates.xml`.
  Verified (source) as a reported component relationship, not as proof of the
  exact template name or native call site:
  https://www.moddb.com/mods/vanilla-ui-plus/forum/thread/ui-bug-question
- `<template>` definitions do not create children by themselves. Verified
  (source): GECK says AddTileFromTemplate is required to use a template, and
  its arguments include the target component path, template name, and optional
  alternate name:
  https://geckwiki.com/index.php?title=Template
  https://geckwiki.com/index.php?title=AddTileFromTemplate
- Runtime trees may also gain nodes from includes, InjectUIComponent,
  InjectUIXML, AddTileFromTemplate, UIO, and the game itself. Verified
  (source): GECK XML Node Viewer documentation:
  https://geckwiki.com/index.php?title=XML_Node_Viewer
- Exact child creation for the vanilla HitPoints compass sub-tree and any
  additional ActionPoints/Compass children, including every template instance
  and native AddTileFromTemplate parent path, remains unverified. No engine
  call site or vanilla script trace is available here; do not synthesize
  children until the real menu files or runtime trace identify them.
*/

#[cfg(test)]
mod runtime_tests {
    use super::*;

    fn file_reader(xml: &'static str) -> impl FnMut(&str) -> Option<(Vec<u8>, String)> {
        move |path| {
            if path.eq_ignore_ascii_case("menus\\test.xml") {
                Some((xml.as_bytes().to_vec(), "runtime-test".to_owned()))
            } else {
                None
            }
        }
    }

    fn evaluated_number(tiles: &[EvaluatedTile], path: &str, field: &str) -> f64 {
        let tile = tiles.iter().find(|tile| tile.path.eq_ignore_ascii_case(path)).unwrap();
        let value = match field {
            "x" => &tile.x,
            "y" => &tile.y,
            "width" => &tile.width,
            "height" => &tile.height,
            _ => panic!("unsupported test field"),
        };
        value.as_ref().unwrap().as_number().unwrap()
    }

    #[test]
    fn runtime_trait_write_recomputes_dependent_copy() {
        let xml = r#"<menu name="Root"><rect name="Bar"><width><copy src="me()" trait="user1"/><mul>100</mul></width></rect></menu>"#;
        let mut instance = MenuInstance::load("menus\\test.xml", 960.0, 544.0, file_reader(xml), &EmptyMenuEnvironment).unwrap();
        assert_eq!(instance.tile_index("Root/Bar"), Some(1));
        assert!(instance.set_trait("Root/Bar", "user1", MenuValue::Number(0.25)));
        let first = instance.evaluate(&EmptyMenuEnvironment);
        assert_eq!(evaluated_number(first, "Root/Bar", "width"), 25.0);
        assert!(instance.set_trait("Root/Bar", "user1", MenuValue::Number(0.75)));
        let second = instance.evaluate(&EmptyMenuEnvironment);
        assert_eq!(evaluated_number(second, "Root/Bar", "width"), 75.0);
        assert!(!instance.set_trait("Root/Missing", "user1", MenuValue::Number(1.0)));
    }
    #[test]
    fn compass_change_only_evaluates_dependent_tiles() {
        let xml = r#"<menu name="Root">
            <rect name="Compass"><_heading>0</_heading></rect>
            <rect name="Needle"><x><copy src="Compass" trait="_heading"/></x></rect>
            <rect name="Unrelated"><x>7</x></rect>
        </menu>"#;
        let mut instance = MenuInstance::load(
            "menus\\test.xml", 960.0, 544.0, file_reader(xml), &EmptyMenuEnvironment,
        ).unwrap();
        instance.evaluate(&EmptyMenuEnvironment);
        assert_eq!(instance.last_evaluated_tile_count(), 4);
        assert!(instance.set_trait("Root/Compass", "_heading", MenuValue::Number(42.0)));
        let tiles = instance.evaluate_incremental(&EmptyMenuEnvironment);
        assert_eq!(evaluated_number(tiles, "Root/Needle", "x"), 42.0);
        assert_eq!(evaluated_number(tiles, "Root/Unrelated", "x"), 7.0);
        assert_eq!(instance.last_evaluated_tile_count(), 2);
        let compass = instance.tile_index("Root/Compass").unwrap();
        let needle = instance.tile_index("Root/Needle").unwrap();
        assert!(instance.last_evaluated_indices().contains(&compass));
        assert!(instance.last_evaluated_indices().contains(&needle));
        assert!(instance.set_trait("Root/Compass", "_heading", MenuValue::Number(42.0)));
        instance.evaluate_incremental(&EmptyMenuEnvironment);
        assert_eq!(instance.last_evaluated_tile_count(), 0);
    }
    #[test]
    fn repeated_hud_trait_access_is_case_insensitive_and_path_lookup_is_fast_path_safe() {
        let xml = r#"<menu name="Root"><rect name="Parent"/><rect name="Bar"/></menu>"#;
        let mut instance = MenuInstance::load("menus\\test.xml", 960.0, 544.0, file_reader(xml), &EmptyMenuEnvironment).unwrap();
        assert_eq!(instance.tile_index("data/Root//Bar"), Some(2));
        assert_eq!(instance.tile_index("Root/Parent/../Bar"), Some(2));
        assert!(instance.set_trait("data\\Root\\Bar", "User1", MenuValue::Number(0.25)));
        assert!(instance.set_trait("Root/Bar", "user1", MenuValue::Number(0.75)));
        assert_eq!(instance.runtime_values[2].len(), 1);
        assert_eq!(instance.trait_value("ROOT\\BAR", "USER1").unwrap().as_number(), Some(0.75));
    }
    #[test]
    fn named_sibling_reference_resolves_when_target_is_after_source() {
        let xml = r#"<menu name="Root"><rect name="Consumer"><x><copy src="sibling(target)" trait="width"/></x></rect><rect name="target"><width>37</width></rect></menu>"#;
        let mut instance = MenuInstance::load("menus\\test.xml", 960.0, 544.0, file_reader(xml), &EmptyMenuEnvironment).unwrap();
        let tiles = instance.evaluate(&EmptyMenuEnvironment);
        assert_eq!(evaluated_number(tiles, "Root/Consumer", "x"), 37.0);
        assert!(instance.converged());
    }

    #[test]
    fn offline_wrapper_matches_persistent_instance_evaluation() {
        let xml = r#"<menu name="Root"><rect name="A"><x><copy>10</copy><add>5</add></x><width><copy src="screen()" trait="width"/><div>2</div></width></rect></menu>"#;
        let wrapped = evaluate_menu("menus\\test.xml", 960.0, 544.0, file_reader(xml), &EmptyMenuEnvironment).unwrap();
        let mut instance = MenuInstance::load("menus\\test.xml", 960.0, 544.0, file_reader(xml), &EmptyMenuEnvironment).unwrap();
        instance.evaluate(&EmptyMenuEnvironment);
        let retained = instance.into_evaluation();
        assert_eq!(format_evaluation(&wrapped), format_evaluation(&retained));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct TestEnvironment {
        strings: BTreeMap<String, String>,
        io: BTreeMap<String, MenuValue>,
        templates: Vec<TemplateInstance>,
        named_menu: BTreeMap<(String, String), MenuValue>,
        random: Option<u32>,
    }
    impl MenuEnvironment for TestEnvironment {
        fn resolve_game_string(&self, entity: &str) -> Option<String> { self.strings.get(entity).cloned() }
        fn io_trait(&self, name: &str) -> Option<MenuValue> { self.io.get(&name.to_ascii_lowercase()).cloned() }
        fn template_instances(&self, _menu_path: &str) -> Vec<TemplateInstance> { self.templates.clone() }
        fn named_menu_trait(&self, menu: &str, trait_name: &str) -> Option<MenuValue> {
            self.named_menu.get(&(menu.to_ascii_lowercase(), trait_name.to_ascii_lowercase())).cloned()
        }
        fn random_integer(&self, upper_exclusive: u32) -> Option<u32> {
            self.random.filter(|v| *v < upper_exclusive)
        }
    }

    fn eval(xml_files: &[(&str, &str)], main: &str, env: &dyn MenuEnvironment) -> MenuEvaluation {
        let mut data = BTreeMap::new();
        for (path, xml) in xml_files { data.insert(normalize_path(path), (xml.as_bytes().to_vec(), "test".to_owned())); }
        evaluate_menu(main, 960.0, 544.0, |p| data.get(p).cloned(), env).unwrap()
    }

    fn tile<'a>(result: &'a MenuEvaluation, name: &str) -> &'a EvaluatedTile {
        result.tiles.iter().find(|t| t.name.as_deref() == Some(name)).unwrap()
    }

    fn number(value: &Option<MenuValue>) -> f64 { value.as_ref().unwrap().as_number().unwrap() }

    #[test]
    fn missing_tile_trait_reads_use_geck_geometry_and_text_defaults() {
        let xml = r#"<menu name="Root">
            <rect name="A">
                <x><copy src="me()" trait="width"/></x>
                <y><copy src="parent()" trait="height"/></y>
                <width><copy src="sibling(box)" trait="x"/></width>
                <height><copy src="sibling(top)" trait="height"/></height>
                <alpha><copy src="me()" trait="mouseover"/></alpha>
            </rect>
            <rect name="box"/>
            <rect name="top"/>
            <rect name="Button"><x><copy src="child(button_text)" trait="width"/></x><text name="button_text"/></rect>
            <image name="Icon"><_Filename_0>Interface\\HUD\\icon.dds</_Filename_0><string><copy>0</copy><copy src="me()" trait="_Filename_"/></string></image>
            <text name="Label"><font><copy src="me()" trait="font"/></font></text>
        </menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        let a = tile(&result, "A");
        assert_eq!(number(&a.x), 0.0);
        assert_eq!(number(&a.y), 0.0);
        assert_eq!(number(&a.width), 0.0);
        assert_eq!(number(&a.height), 0.0);
        assert_eq!(number(&a.alpha), 0.0);
        assert_eq!(number(&tile(&result, "Button").x), 0.0);
        assert!(tile(&result, "Icon").string.as_ref().unwrap().as_text().ends_with("icon.dds"));
        assert_eq!(tile(&result, "Label").traits.get("font").and_then(MenuValue::as_number), Some(1.0));
    }

    #[test]
    fn repairs_mismatched_end_tags_and_warns_instead_of_failing() {
        let result = eval(&[("menus\\test.xml", "<menu name='Root'><rect name='A'><hotrect name='B'></rect></rect></hotrect></menu>")], "menus\\test.xml", &EmptyMenuEnvironment);
        assert_eq!(result.tiles.len(), 3);
        assert!(!result.warnings.is_empty());
    }

    #[test]
    fn expands_include_and_script_observed_template_instance() {
        let files = [
            ("menus\\test.xml", r#"<menu name="Root"><include src="prefab.xml"/><rect name="Parent"/><template name="card"><rect name="prototype"><width>64</width><height>20</height></rect></template></menu>"#),
            ("menus\\prefab.xml", r#"<prefab><rect name="included"><x>7</x></rect></prefab>"#),
        ];
        let mut env = TestEnvironment::default();
        env.templates.push(TemplateInstance {
            parent_path: "Root/Parent".to_owned(),
            template_name: "card".to_owned(),
            tile_name: Some("cardA".to_owned()),
        });
        let result = eval(&files, "menus\\test.xml", &env);
        assert!(result.tiles.iter().any(|t| t.name.as_deref() == Some("included")));
        assert!(result.tiles.iter().any(|t| t.name.as_deref() == Some("cardA")));
        assert!(!result.tiles.iter().any(|t| t.name.as_deref() == Some("prototype")));
    }

    #[test]
    fn folds_math_conditionals_and_screen_references() {
        let xml = r#"<menu name="Root"><rect name="A"><x><copy>10</copy><add>5</add><mul>2</mul></x><width><copy src="screen()" trait="width"/><div>2</div></width><visible><copy>1</copy><onlyif><copy>2</copy><eq>2</eq></onlyif></visible><alpha><copy>10</copy><abs/></alpha></rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        let a = tile(&result, "A");
        assert_eq!(number(&a.x), 30.0);
        assert_eq!(number(&a.width), 480.0);
        assert_eq!(number(&a.visible), 1.0);
        assert_eq!(number(&a.alpha), 10.0);
    }

    #[test]
    fn covers_remaining_arithmetic_and_comparison_operators() {
        let xml = r#"<menu name="Root"><rect name="A">
            <x><copy>10</copy><sub>2</sub></x>
            <y><copy>8</copy><mod>3</mod></y>
            <width><copy>10</copy><min>5</min></width>
            <height><copy>10</copy><max>15</max></height>
            <visible><copy>5</copy><lte>5</lte></visible>
            <alpha><copy>5</copy><gte>6</gte></alpha>
            <depth><copy>5</copy><neq>5</neq></depth>
        </rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        let a = tile(&result, "A");
        assert_eq!(number(&a.x), 8.0);
        assert_eq!(number(&a.y), 2.0);
        assert_eq!(number(&a.width), 5.0);
        assert_eq!(number(&a.height), 15.0);
        assert_eq!(number(&a.visible), 1.0);
        assert_eq!(number(&a.alpha), 0.0);
        assert_eq!(number(&a.depth), 0.0);
    }

    #[test]
    fn covers_or_not_string_copy_and_unary_rounding() {
        let xml = r#"<menu name="Root"><rect name="A">
            <x><copy>0</copy><or>2</or></x>
            <y><copy>1</copy><not>1</not></y>
            <width><copy>th</copy><copy>ousand</copy></width>
            <height><copy>2.6</copy><floor/></height>
            <alpha><copy>2.1</copy><ceil/></alpha>
            <depth><copy>2.5</copy><round/></depth>
        </rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        let a = tile(&result, "A");
        assert_eq!(number(&a.x), 1.0);
        assert_eq!(number(&a.y), 0.0);
        assert_eq!(a.width.as_ref().unwrap().as_text(), "thousand");
        assert_eq!(number(&a.height), 2.0);
        assert_eq!(number(&a.alpha), 3.0);
        assert_eq!(number(&a.depth), 3.0);
    }

    #[test]
    fn unary_abs_applies_after_the_documented_nested_addition() {
        let xml = r#"<menu name="Root"><rect name="A"><x><copy>5</copy><abs>-5</abs></x></rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        assert_eq!(number(&tile(&result, "A").x), 0.0);
    }

    #[test]
    fn random_operator_uses_environment_rng_instead_of_fabricating_a_value() {
        let xml = r#"<menu name="Root"><rect name="A"><x><copy>0</copy><rand>10</rand></x></rect></menu>"#;
        let mut env = TestEnvironment::default();
        env.random = Some(7);
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &env);
        assert_eq!(number(&tile(&result, "A").x), 7.0);

        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        assert!(result.warnings.iter().any(|w| w.contains("no engine RNG")));
    }

    #[test]
    fn resolves_sibling_parent_and_io_references() {
        let xml = r#"<menu name="Root"><rect name="First"><width>21</width></rect><rect name="Second"><x><copy src="sibling()" trait="width"/></x><y><copy src="parent()" trait="width"/></y><alpha><copy src="io()" trait="_custom"/></alpha></rect><width>90</width></menu>"#;
        let mut env = TestEnvironment::default();
        env.io.insert("_custom".into(), MenuValue::Number(0.75));
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &env);
        let second = tile(&result, "Second");
        assert_eq!(number(&second.x), 21.0);
        assert_eq!(number(&second.y), 90.0);
        assert_eq!(number(&second.alpha), 0.75);
    }

    #[test]
    fn resolves_persistent_or_other_menu_traits_through_environment() {
        let xml = r#"<menu name="DialogMenu"><rect name="A"><x><copy src="HUDMainMenu" trait="_hud_x"/></x></rect></menu>"#;
        let mut env = TestEnvironment::default();
        env.named_menu.insert(("hudmainmenu".into(), "_hud_x".into()), MenuValue::Number(123.0));
        let result = eval(&[("menus\\dialog\\dialog_menu.xml", xml)], "menus\\dialog\\dialog_menu.xml", &env);
        assert_eq!(number(&tile(&result, "A").x), 123.0);
    }

    #[test]
    fn resolves_me_child_descendants_and_globals() {
        let files = [
            ("menus\\test.xml", r#"<menu name="Root"><rect name="Parent"><width>33</width><x><copy src="me()" trait="width"/></x><rect name="WrapperA"><rect name="Pick"><height>17</height></rect></rect><rect name="WrapperB"><rect name="Pick"><height>29</height></rect></rect><y><copy src="child(Pick)" trait="height"/></y><alpha><copy src="globals" trait="_line"/></alpha></rect></menu>"#),
            ("menus\\globals.xml", r#"<globals><_line>0.625</_line></globals>"#),
        ];
        let result = eval(&files, "menus\\test.xml", &EmptyMenuEnvironment);
        let parent = tile(&result, "Parent");
        assert_eq!(number(&parent.x), 33.0);
        // The last matching descendant wins, not the first direct child.
        assert_eq!(number(&parent.y), 29.0);
        assert_eq!(number(&parent.alpha), 0.625);
    }
    #[test]
    fn globals_function_reads_the_vanilla_line_thickness_root_trait() {
        let files = [
            ("menus\\test.xml", r#"<menu name="Root"><rect name="Frame"><width><copy src="globals()" trait="_line_thickness"/></width></rect></menu>"#),
            ("menus\\globals.xml", r#"<globals><_line_thickness>2.5</_line_thickness></globals>"#),
        ];
        let result = eval(&files, "menus\\test.xml", &EmptyMenuEnvironment);
        assert_eq!(number(&tile(&result, "Frame").width), 2.5);
        assert!(!result.warnings.iter().any(|warning| warning == "required menu source missing: menus\\globals.xml"));
    }
    #[test]
    fn missing_globals_file_is_reported_when_menu_references_globals() {
        let xml = r#"<menu name="Root"><rect name="Frame"><width><copy src="globals()" trait="_line_thickness"/></width></rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        assert!(result.warnings.iter().any(|warning| warning == "required menu source missing: menus\\globals.xml"));
    }
    #[test]
    fn resolves_true_false_and_string_entities_without_inventing_string_text() {
        let xml = r#"<menu name="Root"><rect name="A"><visible>&true;</visible><alpha>&false;</alpha><string>&-sAccept;</string></rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        let a = tile(&result, "A");
        assert_eq!(number(&a.visible), 1.0);
        assert_eq!(number(&a.alpha), 0.0);
        assert!(a.string.as_ref().unwrap().as_text().contains("-sAccept"));
        assert!(result.warnings.iter().any(|w| w.contains("-sAccept")));

        let mut env = TestEnvironment::default();
        env.strings.insert("-sAccept".into(), "Accept".into());
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &env);
        assert_eq!(tile(&result, "A").string.as_ref().unwrap().as_text(), "Accept");
    }

    /// c-269 (I7): list_box.xml's highlight box without a selection
    /// (`_highlight_y` -1, `_selected_height` 0) is hidden, so its box.xml
    /// frame segments are not drawn (they were the stray menu lines).
    #[test]
    fn list_box_highlight_without_selection_is_hidden() {
        let xml = r#"<menu name="Root"><hotrect name="List">
            <_enabled>&true;</_enabled><_highlight_y>-1</_highlight_y><_selected_height>0</_selected_height>
            <hotrect name="lb_highlight_box">
                <visible>
                    <copy src="me()" trait="y"/>
                    <add src="parent()" trait="_selected_height"/>
                    <gte> 0 </gte>
                    <and src="parent()" trait="_enabled"/>
                    <and><copy src="sibling(lb_scrollbar)" trait="_number_of_items"/><gt> 0 </gt></and>
                </visible>
                <y><copy src="parent()" trait="_highlight_y"/></y>
                <_box_visible>&true;</_box_visible>
                <image name="top"><visible><copy src="parent()" trait="_box_visible"/></visible></image>
            </hotrect>
            <image name="lb_scrollbar"><_number_of_items>3</_number_of_items></image>
        </hotrect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        assert_eq!(number(&tile(&result, "lb_highlight_box").visible), 0.0);
        // The child keeps its own &true; (1); the hidden parent culls it.
        assert_eq!(number(&tile(&result, "top").visible), 1.0);
    }

    /// c-269: `<onlyif src=.. trait=../>` tests the referenced trait (engine
    /// operand), not the running value.
    #[test]
    fn onlyif_with_src_tests_the_referenced_trait() {
        let xml = r#"<menu name="Root">
            <rect name="Off"><_box_visible>&false;</_box_visible><alpha><copy>40</copy><onlyif src="me()" trait="_box_visible"/></alpha></rect>
            <rect name="On"><_box_visible>&true;</_box_visible><alpha><copy>40</copy><onlyif src="me()" trait="_box_visible"/></alpha></rect>
            <rect name="Not"><_box_visible>&true;</_box_visible><alpha><copy>40</copy><onlyifnot src="me()" trait="_box_visible"/></alpha></rect>
        </menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        assert_eq!(number(&tile(&result, "Off").alpha), 0.0);
        assert_eq!(number(&tile(&result, "On").alpha), 40.0);
        assert_eq!(number(&tile(&result, "Not").alpha), 0.0);
    }

    /// c-269: a text tile's width/height are the laid-out text size; sibling
    /// lines placed after a title move with it (container/inventory headlines).
    #[test]
    fn text_tile_size_comes_from_the_environment_and_propagates() {
        struct Measure;
        impl MenuEnvironment for Measure {
            fn text_size(&self, _font: f64, text: &str, _wrap: f64, _lines: f64) -> Option<(f64, f64)> {
                Some((text.len() as f64 * 10.0, 20.0))
            }
        }
        let xml = r#"<menu name="Root"><rect name="Head">
            <text name="Title"><string>ITEMS</string><width>999</width></text>
            <image name="Line"><x><copy src="sibling(Title)" trait="width"/><add>40</add></x></image>
        </rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &Measure);
        assert_eq!(number(&tile(&result, "Title").width), 50.0);
        assert_eq!(number(&tile(&result, "Title").height), 20.0);
        assert_eq!(number(&tile(&result, "Line").x), 90.0);
        // Without fonts the XML values stay.
        let plain = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        assert_eq!(number(&tile(&plain, "Title").width), 999.0);
    }

    #[test]
    fn engine_logic_and_comparisons_answer_one_or_zero() {
        let xml = r#"<menu name="Root"><rect name="A"><x><copy>5</copy><gt>2</gt></x><y><copy>5</copy><eq>4</eq></y><visible><copy>1</copy><onlyifnot><copy>0</copy></onlyifnot></visible><alpha><copy>2</copy><and>2</and></alpha></rect></menu>"#;
        let result = eval(&[("menus\\test.xml", xml)], "menus\\test.xml", &EmptyMenuEnvironment);
        let a = tile(&result, "A");
        assert_eq!(number(&a.x), 1.0);
        assert_eq!(number(&a.y), 0.0);
        assert_eq!(number(&a.visible), 1.0);
        assert_eq!(number(&a.alpha), 1.0);
    }

    #[test]
    fn include_cycles_and_unresolved_template_invocations_report_warnings() {
        let files = [
            ("menus\\a.xml", r#"<menu name="A"><include src="b.xml"/></menu>"#),
            ("menus\\b.xml", r#"<menu name="B"><include src="a.xml"/></menu>"#),
        ];
        let mut env = TestEnvironment::default();
        env.templates.push(TemplateInstance {
            parent_path: "A".to_owned(),
            template_name: "missing".to_owned(),
            tile_name: None,
        });
        let result = eval(&files, "menus\\a.xml", &env);
        assert!(result.warnings.iter().any(|w| w.contains("cycle")));
        assert!(result.warnings.iter().any(|w| w.contains("unresolved AddTileFromTemplate")));
    }
}
#[cfg(test)]
mod safe_zone_tests {
    use super::*;
    #[test]
    fn screen_crop_traits_default_to_the_ini_safe_zone() {
        assert_eq!(screen_value("cropx", 960.0, 544.0, &EmptyMenuEnvironment), Some(MenuValue::Number(15.0)));
        assert_eq!(screen_value("CropY", 960.0, 544.0, &EmptyMenuEnvironment), Some(MenuValue::Number(15.0)));
    }
    #[test]
    fn resolutionconverter_gives_owner_chosen_line_pixels() {
        let value = screen_value("resolutionconverter", 1694.1176470588234, 960.0, &EmptyMenuEnvironment)
            .and_then(|value| value.as_number())
            .unwrap();
        // engine: 960/height (2-px lines); c-274 CHOICE: LINE_PIXEL_FACTOR (0.75 → 1.5 px)
        assert!((value - (960.0 / 544.0) * LINE_PIXEL_FACTOR).abs() < 1.0e-9);
    }
}
