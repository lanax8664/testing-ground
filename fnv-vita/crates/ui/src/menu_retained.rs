//! c-P1: retained draw list for a menu that changes every frame (the HUD).
//!
//! `RetainedMenu` is built once from an evaluated `MenuInstance` (the original
//! XML stays the only layout source). At build time every (tile, trait) pair
//! becomes an integer slot and every XML trait source (literal + operator
//! chain) is compiled into a few `Step`s that mirror `menu_eval`'s
//! `evaluate_trait_source` / `apply_operator` / `operator_operand` line for
//! line, with `src=` references resolved to slots and `screen()`/`&-s...;`
//! values folded to constants (the `MenuInstance` contract already says a
//! changed `MenuEnvironment` needs a full `evaluate`).
//!
//! Per frame, a trait write is a cached pointer lookup plus a slot store; the
//! update pops changed slots in topological order (early cut-off when a value
//! does not change), and only draw items whose own fields or inherited
//! visible/x/y/locus changed are rebuilt. Anything the compiler cannot prove
//! exact (`<rand>`, live `io()`/other-menu sources, dependency cycles, or a
//! slot whose compiled value differs from the evaluator's fixed point at load)
//! is marked fallback: touching it replays the pending writes into the owned
//! `MenuInstance` and runs `evaluate_incremental`, then copies its values back.

use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

use crate::hud_driver::HudTileWriter;
use crate::menu_eval::{
    canonical_operator, compare_values, is_operator_tag, is_tile_tag, parse_value, resolve_entities,
    resolve_source, screen_value, EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue, SourceRef,
    Tile, TraitSource,
};
use crate::menus::XmlNode;

const NO_INDEX: u32 = u32::MAX;

/// Draw-relevant trait names, in field order.
const FIELD_NAMES: [&str; FIELD_COUNT] = [
    "x", "y", "visible", "alpha", "red", "green", "blue", "width", "height", "zoom", "font", "justify",
    "locus", "filename", "string", "wrapwidth",
];
const FIELD_COUNT: usize = 16;
const F_X: usize = 0;
const F_Y: usize = 1;
const F_VISIBLE: usize = 2;
const F_ALPHA: usize = 3;
const F_RED: usize = 4;
const F_GREEN: usize = 5;
const F_BLUE: usize = 6;
const F_WIDTH: usize = 7;
/// c-269: text wrap width (renderers wrap like Font::PrepText).
const F_WRAPWIDTH: usize = 15;
const F_HEIGHT: usize = 8;
const F_ZOOM: usize = 9;
const F_FONT: usize = 10;
const F_JUSTIFY: usize = 11;
const F_LOCUS: usize = 12;
const F_FILENAME: usize = 13;
const F_STRING: usize = 14;
/// Slot affects its own tile's draw item.
const DRAW_SELF: u8 = 1;
/// Slot affects descendants too (visible/x/y/locus are inherited).
const DRAW_INHERIT: u8 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DrawKind {
    Image,
    Text,
    Other,
}
impl DrawKind {
    fn of(kind: &str) -> DrawKind {
        if kind.eq_ignore_ascii_case("image") {
            DrawKind::Image
        } else if kind.eq_ignore_ascii_case("text") {
            DrawKind::Text
        } else {
            DrawKind::Other
        }
    }
}

/// Renderer-independent draw data of one main-menu tile, in the menu's virtual
/// coordinates. Field rules are those of the Vita HUD renderer: `visible`
/// is false when the tile or any ancestor has `visible == 0`; x/y add the own
/// x/y of every ancestor whose `locus != 0`; colour channels default to 255
/// and are clamped; `font` defaults to 1 clamped to 1..=9; `justify` defaults
/// to 1; `filename` is set only for a non-empty text value; `text` formats a numeric
/// `string` the way `MenuValue::as_text` does.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawItem {
    pub kind: DrawKind,
    pub visible: bool,
    pub x: f32,
    pub y: f32,
    pub alpha: f32,
    pub rgb: [u8; 3],
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub zoom: Option<f32>,
    pub font: u8,
    pub justify: u8,
    pub filename: Option<String>,
    pub text: Option<String>,
    /// c-269: `wrapwidth` of a text tile (0/None = no wrapping).
    pub wrap_width: Option<f32>,
}
/// c-269: drawn size of an image tile. Engine (TileImage update, nv-rs bsmenu/tile.rs):
/// `zoom` only scales the texture-size traits filewidth/fileheight (0 = 100 %,
/// negative = unscaled); the quad uses the `width`/`height` traits. Without
/// them we fall back to the zoomed texture size.
pub fn image_draw_size(width: Option<f32>, height: Option<f32>, zoom: Option<f32>, natural: (f32, f32)) -> (f32, f32) {
    let factor = match zoom { Some(z) if z > 0.0 => z / 100.0, _ => 1.0 };
    (width.unwrap_or(natural.0 * factor), height.unwrap_or(natural.1 * factor))
}

impl DrawItem {
    fn empty(kind: DrawKind) -> DrawItem {
        DrawItem {
            kind,
            visible: false,
            x: 0.0,
            y: 0.0,
            alpha: 255.0,
            rgb: [255; 3],
            width: None,
            height: None,
            zoom: None,
            font: 1,
            justify: 1,
            filename: None,
            text: None,
            wrap_width: None,
        }
    }
}

fn number_of(value: Option<&MenuValue>) -> Option<f32> {
    let value = value?.as_number()?;
    value.is_finite().then_some(value as f32)
}
fn channel_of(value: Option<&MenuValue>) -> u8 {
    number_of(value).unwrap_or(255.0).clamp(0.0, 255.0) as u8
}
fn same_f32(a: f32, b: f32) -> bool {
    a.to_bits() == b.to_bits()
}
fn same_opt_f32(a: Option<f32>, b: Option<f32>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => same_f32(a, b),
        (None, None) => true,
        _ => false,
    }
}

fn chain_visible(
    index: usize,
    len: usize,
    parent: impl Fn(usize) -> Option<usize>,
    number: impl Fn(usize, usize) -> Option<f32>,
) -> bool {
    let mut current = Some(index);
    let mut remaining = len;
    while let Some(at) = current {
        if at >= len || remaining == 0 {
            return false;
        }
        if number(at, F_VISIBLE).map_or(false, |visible| visible == 0.0) {
            return false;
        }
        current = parent(at);
        remaining -= 1;
    }
    true
}
fn chain_position(
    index: usize,
    len: usize,
    parent: impl Fn(usize) -> Option<usize>,
    number: impl Fn(usize, usize) -> Option<f32>,
) -> (f32, f32) {
    if index >= len {
        return (0.0, 0.0);
    }
    let mut x = number(index, F_X).unwrap_or(0.0);
    let mut y = number(index, F_Y).unwrap_or(0.0);
    let mut current = parent(index);
    let mut remaining = len;
    while let Some(at) = current {
        if at >= len || remaining == 0 {
            break;
        }
        if number(at, F_LOCUS).unwrap_or(0.0) != 0.0 {
            x += number(at, F_X).unwrap_or(0.0);
            y += number(at, F_Y).unwrap_or(0.0);
        }
        current = parent(at);
        remaining -= 1;
    }
    (x, y)
}

/// Update `item` in place; true when any field changed. Text buffers are reused.
fn fill_item<'v>(
    item: &mut DrawItem,
    kind: DrawKind,
    visible: bool,
    position: (f32, f32),
    get: impl Fn(usize) -> Option<&'v MenuValue>,
) -> bool {
    let mut changed = false;
    macro_rules! set {
        ($field:expr, $value:expr, $same:expr) => {{
            let value = $value;
            if !$same(&$field, &value) {
                $field = value;
                changed = true;
            }
        }};
    }
    set!(item.kind, kind, |a: &DrawKind, b: &DrawKind| a == b);
    let filename = match get(F_FILENAME) {
        Some(MenuValue::Text(name)) if !name.trim().is_empty() => Some(name),
        _ => None,
    };
    let drawable = visible && (kind != DrawKind::Image || filename.is_some());
    set!(item.visible, drawable, |a: &bool, b: &bool| a == b);
    set!(item.x, position.0, |a: &f32, b: &f32| same_f32(*a, *b));
    set!(item.y, position.1, |a: &f32, b: &f32| same_f32(*a, *b));
    set!(item.alpha, number_of(get(F_ALPHA)).unwrap_or(255.0), |a: &f32, b: &f32| same_f32(*a, *b));
    let rgb = [channel_of(get(F_RED)), channel_of(get(F_GREEN)), channel_of(get(F_BLUE))];
    set!(item.rgb, rgb, |a: &[u8; 3], b: &[u8; 3]| a == b);
    let same_opt = |a: &Option<f32>, b: &Option<f32>| same_opt_f32(*a, *b);
    set!(item.width, number_of(get(F_WIDTH)), same_opt);
    set!(item.height, number_of(get(F_HEIGHT)), same_opt);
    set!(item.zoom, number_of(get(F_ZOOM)), same_opt);
    set!(item.wrap_width, number_of(get(F_WRAPWIDTH)), same_opt);
    let font = number_of(get(F_FONT)).unwrap_or(1.0).trunc().clamp(1.0, 9.0) as u8;
    set!(item.font, font, |a: &u8, b: &u8| a == b);
    let justify = number_of(get(F_JUSTIFY)).unwrap_or(1.0).trunc() as u8;
    set!(item.justify, justify, |a: &u8, b: &u8| a == b);
    match filename {
        Some(name) => {
            if item.filename.as_deref() != Some(name.as_str()) {
                match &mut item.filename {
                    Some(cached) => cached.clone_from(name),
                    None => item.filename = Some(name.clone()),
                }
                changed = true;
            }
        }
        _ => {
            if item.filename.is_some() {
                item.filename = None;
                changed = true;
            }
        }
    }
    match get(F_STRING) {
        Some(MenuValue::Text(text)) => {
            if item.text.as_deref() != Some(text.as_str()) {
                match &mut item.text {
                    Some(cached) => cached.clone_from(text),
                    None => item.text = Some(text.clone()),
                }
                changed = true;
            }
        }
        Some(number @ MenuValue::Number(_)) => {
            let formatted = number.as_text();
            if item.text.as_deref() != Some(formatted.as_str()) {
                item.text = Some(formatted);
                changed = true;
            }
        }
        None => {
            if item.text.is_some() {
                item.text = None;
                changed = true;
            }
        }
    }
    changed
}

/// Reference rebuild: draw items straight from `MenuInstance::evaluate` output.
/// The retained list must equal this after every update.
pub fn build_draw_items(tiles: &[EvaluatedTile], out: &mut Vec<DrawItem>) {
    out.clear();
    let len = tiles.len();
    let parent = |at: usize| tiles[at].parent_index;
    let number = |at: usize, field: usize| number_of(tiles[at].traits.get(FIELD_NAMES[field]));
    for (index, tile) in tiles.iter().enumerate() {
        let kind = DrawKind::of(&tile.kind);
        let mut item = DrawItem::empty(kind);
        let visible = chain_visible(index, len, parent, number);
        let position = chain_position(index, len, parent, number);
        fill_item(&mut item, kind, visible, position, |field| tile.traits.get(FIELD_NAMES[field]));
        out.push(item);
    }
}

// ---------------------------------------------------------------- compiled code

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Copy,
    Add,
    Sub,
    Mul,
    Div,
    Mod,
    Min,
    Max,
    Abs,
    Ceil,
    Floor,
    Round,
    And,
    Or,
    Not,
    Eq,
    Neq,
    Lt,
    Gt,
    Lte,
    Gte,
    OnlyIf,
    OnlyIfNot,
    /// Operators `apply_operator` does not implement: the accumulated value is kept.
    Unsupported,
}

/// `default_tile_trait` for an absent value of a referenced tile.
#[derive(Debug, Clone, Copy)]
enum ReadDefault {
    None,
    Zero,
    One,
    /// `_filename_`: that tile's `filename` value, else "".
    FilenameOf(u32),
}

#[derive(Debug, Clone, Copy)]
enum Operand {
    Null,
    Const(u32),
    Slot(u32, ReadDefault),
    Nested(u32),
}

#[derive(Debug, Clone, Copy)]
enum Step {
    /// Literal text of the trait (or nested) node: replaces the accumulator.
    Set(u32),
    /// A nested tile tag inside a trait resets the two-copy concatenation state.
    ResetCopy,
    Apply { op: Op, arg: Operand, is_copy: bool },
}

#[derive(Debug, Clone, Copy)]
struct Seq {
    start: u32,
    len: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    /// No XML source: value = runtime write or seed.
    Plain,
    Compiled(u32),
    /// Exactness not proven: recompute through the owned `MenuInstance`.
    Fallback,
}

#[derive(Default)]
struct SlotTable {
    tile: Vec<u32>,
    name: Vec<Box<str>>,
    per_tile: Vec<Vec<u32>>,
}
impl SlotTable {
    fn find(&self, tile: usize, name: &str) -> Option<u32> {
        self.per_tile.get(tile)?.iter().copied().find(|&slot| self.name[slot as usize].eq_ignore_ascii_case(name))
    }
    fn get_or_create(&mut self, tile: usize, name: &str) -> u32 {
        if let Some(slot) = self.find(tile, name) {
            return slot;
        }
        let slot = self.tile.len() as u32;
        self.tile.push(tile as u32);
        self.name.push(name.to_ascii_lowercase().into_boxed_str());
        self.per_tile[tile].push(slot);
        slot
    }
}

struct Compiler<'a> {
    tiles: &'a [Tile],
    main_root: usize,
    globals_root: Option<usize>,
    screen_width: f64,
    screen_height: f64,
    env: &'a dyn MenuEnvironment,
    slots: &'a mut SlotTable,
    consts: &'a mut Vec<MenuValue>,
    steps: &'a mut Vec<Step>,
    seqs: &'a mut Vec<Seq>,
    deps: Vec<u32>,
    fallback: bool,
    ignored_warnings: Vec<String>,
}
impl Compiler<'_> {
    fn constant(&mut self, value: MenuValue) -> u32 {
        self.consts.push(value);
        (self.consts.len() - 1) as u32
    }
    fn literal(&mut self, node: &XmlNode) -> Option<u32> {
        let text = resolve_entities(node.text.trim(), self.env, &mut self.ignored_warnings).into_owned();
        self.ignored_warnings.clear();
        if text.trim().is_empty() {
            None
        } else {
            Some(self.constant(parse_value(&text)))
        }
    }
    fn finish(&mut self, local: Vec<Step>) -> u32 {
        let start = self.steps.len() as u32;
        let len = local.len() as u32;
        self.steps.extend(local);
        self.seqs.push(Seq { start, len });
        (self.seqs.len() - 1) as u32
    }
    /// `evaluate_trait_source`.
    fn trait_source(&mut self, tile: usize, source: &TraitSource) -> u32 {
        let mut local = Vec::new();
        for node in &source.nodes {
            if let Some(value) = self.literal(node) {
                local.push(Step::Set(value));
            }
            for child in &node.children {
                if is_operator_tag(&child.name) {
                    let step = self.apply(tile, child);
                    local.push(step);
                } else if is_tile_tag(&child.name) {
                    local.push(Step::ResetCopy);
                }
            }
        }
        self.finish(local)
    }
    /// `eval_nested_expression` (the caller supplies the initial value at run time).
    fn nested(&mut self, tile: usize, node: &XmlNode) -> u32 {
        let mut local = Vec::new();
        if let Some(value) = self.literal(node) {
            local.push(Step::Set(value));
        }
        for child in &node.children {
            if is_operator_tag(&child.name) {
                let step = self.apply(tile, child);
                local.push(step);
            }
        }
        self.finish(local)
    }
    /// `apply_operator`: which argument form each operator evaluates.
    fn apply(&mut self, tile: usize, node: &XmlNode) -> Step {
        let op = match canonical_operator(&node.name) {
            "copy" => Op::Copy,
            "add" => Op::Add,
            "sub" => Op::Sub,
            "mul" | "mult" => Op::Mul,
            "div" => Op::Div,
            "mod" => Op::Mod,
            "min" => Op::Min,
            "max" => Op::Max,
            "abs" => Op::Abs,
            "ceil" => Op::Ceil,
            "floor" => Op::Floor,
            "round" => Op::Round,
            "and" => Op::And,
            "or" => Op::Or,
            "not" => Op::Not,
            "eq" => Op::Eq,
            "neq" => Op::Neq,
            "lt" => Op::Lt,
            "gt" => Op::Gt,
            "lte" => Op::Lte,
            "gte" => Op::Gte,
            "onlyif" => Op::OnlyIf,
            "onlyifnot" => Op::OnlyIfNot,
            "rand" => {
                // Engine RNG per evaluation: not reproducible by a retained value.
                self.fallback = true;
                Op::Unsupported
            }
            _ => Op::Unsupported,
        };
        let is_copy = node.name.eq_ignore_ascii_case("copy");
        let arg = match op {
            Op::Abs | Op::Ceil | Op::Floor | Op::Round => {
                if !node.text.trim().is_empty() || node.children.iter().any(|c| is_operator_tag(&c.name)) {
                    Operand::Nested(self.nested(tile, node))
                } else {
                    Operand::Null
                }
            }
            _ => self.operand(tile, node),
        };
        Step::Apply { op, arg, is_copy }
    }
    /// `operator_operand` with `resolve_source` done once.
    fn operand(&mut self, tile: usize, node: &XmlNode) -> Operand {
        if let (Some(src), Some(trait_name)) = (node.attribute("src"), node.attribute("trait")) {
            if trait_name.len() > 1 && trait_name.ends_with('_') {
                // c-269: GetUnderscoreValue reads `<name><running value>`; the slot is
                // only known at run time → evaluate through the MenuInstance.
                self.fallback = true;
                return Operand::Null;
            }
            return match resolve_source(src, tile, self.tiles, self.main_root, self.globals_root) {
                Some(SourceRef::Tile(index)) => {
                    let slot = self.slots.get_or_create(index, trait_name);
                    self.deps.push(slot);
                    let default = if ["x", "y", "width", "height", "mouseover"]
                        .iter()
                        .any(|name| trait_name.eq_ignore_ascii_case(name))
                    {
                        ReadDefault::Zero
                    } else if trait_name.eq_ignore_ascii_case("font") && self.tiles[index].kind.eq_ignore_ascii_case("text") {
                        ReadDefault::One
                    } else if trait_name.eq_ignore_ascii_case("_filename_") {
                        let filename = self.slots.get_or_create(index, "filename");
                        self.deps.push(filename);
                        ReadDefault::FilenameOf(filename)
                    } else {
                        ReadDefault::None
                    };
                    Operand::Slot(slot, default)
                }
                Some(SourceRef::Screen) => {
                    match screen_value(trait_name, self.screen_width, self.screen_height, self.env) {
                        Some(value) => Operand::Const(self.constant(value)),
                        None => Operand::Null,
                    }
                }
                Some(SourceRef::Io) => {
                    if self.env.io_trait(trait_name).is_some() {
                        self.fallback = true;
                        Operand::Null
                    } else {
                        // c-269: io() = the menu root tile's own trait.
                        let slot = self.slots.get_or_create(self.main_root, trait_name);
                        self.deps.push(slot);
                        Operand::Slot(slot, ReadDefault::None)
                    }
                }
                Some(SourceRef::Globals) => match self.globals_root {
                    Some(globals) => {
                        let slot = self.slots.get_or_create(globals, trait_name);
                        self.deps.push(slot);
                        Operand::Slot(slot, ReadDefault::None)
                    }
                    None => Operand::Null,
                },
                None => {
                    if self.env.named_menu_trait(src, trait_name).is_some() {
                        self.fallback = true;
                    }
                    Operand::Null
                }
            };
        }
        if let Some(value) = self.literal(node) {
            return Operand::Const(value);
        }
        if node.children.iter().any(|child| is_operator_tag(&child.name)) {
            return Operand::Nested(self.nested(tile, node));
        }
        Operand::Null
    }
}

/// Load-time counters (log them once) and the last update's work.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetainedStats {
    pub tiles: usize,
    pub slots: usize,
    pub compiled_slots: usize,
    pub fallback_slots: usize,
    /// Compiled slots that did not reproduce the evaluator's load-time fixed point (now fallback).
    pub mismatched_at_load: usize,
    pub steps: usize,
    pub fallback_runs: u64,
    pub last_evaluated_slots: usize,
    pub last_changed_items: usize,
}

const PATH_CACHE_SIZE: usize = 256;
const NAME_CACHE_SIZE: usize = 512;

#[derive(Clone)]
struct CacheEntry {
    ptr: usize,
    len: usize,
    tile: u32,
    value: u32,
    text: Box<str>,
}
impl CacheEntry {
    fn empty() -> CacheEntry {
        CacheEntry { ptr: 0, len: 0, tile: NO_INDEX, value: NO_INDEX, text: Box::from("") }
    }
}
/// Open-addressed cache keyed by the string's address (+ tile); the stored copy
/// is compared too, so a reused heap address can never return a stale answer.
struct PtrCache {
    entries: Vec<CacheEntry>,
    used: usize,
}
impl PtrCache {
    fn new(size: usize) -> PtrCache {
        PtrCache { entries: vec![CacheEntry::empty(); size], used: 0 }
    }
    fn hash(ptr: usize, len: usize, tile: u32, mask: usize) -> usize {
        let key = (ptr as u64) ^ ((len as u64) << 40) ^ (u64::from(tile) << 20);
        (key.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize & mask
    }
    fn get(&self, text: &str, tile: u32) -> Option<u32> {
        let mask = self.entries.len() - 1;
        let (ptr, len) = (text.as_ptr() as usize, text.len());
        let mut at = Self::hash(ptr, len, tile, mask);
        for _ in 0..self.entries.len() {
            let entry = &self.entries[at];
            if entry.ptr == 0 {
                return None;
            }
            if entry.ptr == ptr && entry.len == len && entry.tile == tile && *entry.text == *text {
                return Some(entry.value);
            }
            at = (at + 1) & mask;
        }
        None
    }
    fn insert(&mut self, text: &str, tile: u32, value: u32) {
        if self.used * 4 >= self.entries.len() * 3 || text.is_empty() {
            return;
        }
        let mask = self.entries.len() - 1;
        let (ptr, len) = (text.as_ptr() as usize, text.len());
        let mut at = Self::hash(ptr, len, tile, mask);
        loop {
            let entry = &mut self.entries[at];
            if entry.ptr == 0 {
                *entry = CacheEntry { ptr, len, tile, value, text: Box::from(text) };
                self.used += 1;
                return;
            }
            if entry.ptr == ptr && entry.len == len && entry.tile == tile {
                // Same address, different content (a freed and reused buffer): replace.
                entry.value = value;
                entry.text = Box::from(text);
                return;
            }
            at = (at + 1) & mask;
        }
    }
}
struct Caches {
    paths: PtrCache,
    names: PtrCache,
}

/// Compiled, retained form of one evaluated menu. See the module comment.
pub struct RetainedMenu {
    menu: MenuInstance,
    main_tile_count: usize,
    slots: SlotTable,
    base: Vec<Option<MenuValue>>,
    runtime: Vec<Option<MenuValue>>,
    value: Vec<Option<MenuValue>>,
    state: Vec<SlotState>,
    rank: Vec<u32>,
    dep_start: Vec<u32>,
    dep_list: Vec<u32>,
    queued: Vec<bool>,
    heap: BinaryHeap<Reverse<u64>>,
    unsynced: Vec<u32>,
    unsynced_flag: Vec<bool>,
    draw_bits: Vec<u8>,
    consts: Vec<MenuValue>,
    steps: Vec<Step>,
    seqs: Vec<Seq>,
    // Draw list (main tiles only).
    tile_kind: Vec<DrawKind>,
    tile_parent: Vec<Option<usize>>,
    draw_slots: Vec<[u32; FIELD_COUNT]>,
    order: Vec<u32>,
    items: Vec<DrawItem>,
    item_dirty: Vec<bool>,
    inherit_dirty: Vec<bool>,
    inherit_pending: Vec<bool>,
    any_dirty: bool,
    changed: Vec<u32>,
    refreshed: Vec<u32>,
    caches: RefCell<Caches>,
    stats: RetainedStats,
}

impl RetainedMenu {
    /// Run a full `evaluate`, compile every trait source, verify each compiled
    /// slot against that fixed point, and build the draw list.
    pub fn new(mut menu: MenuInstance, env: &dyn MenuEnvironment) -> RetainedMenu {
        menu.evaluate(env);
        let mut slots = SlotTable::default();
        let mut consts = Vec::new();
        let mut steps = Vec::new();
        let mut seqs = Vec::new();
        let mut programs: Vec<(u32, u32, bool, Vec<u32>)> = Vec::new();
        let (main_tile_count, tile_kind, tile_parent, base, runtime, value) = {
            let parts = menu.retained_parts();
            let tile_count = parts.tiles.len();
            slots.per_tile = vec![Vec::new(); tile_count];
            for tile in 0..tile_count {
                for map in [&parts.base_values[tile], &parts.runtime_values[tile], &parts.current_values[tile]] {
                    for name in map.keys() {
                        slots.get_or_create(tile, name);
                    }
                }
                for name in parts.tiles[tile].source_traits.keys() {
                    slots.get_or_create(tile, name);
                }
            }
            for tile in 0..parts.main_tile_count {
                for name in FIELD_NAMES {
                    slots.get_or_create(tile, name);
                }
            }
            for tile in 0..tile_count {
                for (name, source) in &parts.tiles[tile].source_traits {
                    let slot = slots.get_or_create(tile, name);
                    let mut compiler = Compiler {
                        tiles: parts.tiles,
                        main_root: parts.main_root_index,
                        globals_root: parts.globals_root_index,
                        screen_width: parts.screen_width,
                        screen_height: parts.screen_height,
                        env,
                        slots: &mut slots,
                        consts: &mut consts,
                        steps: &mut steps,
                        seqs: &mut seqs,
                        deps: Vec::new(),
                        fallback: false,
                        ignored_warnings: Vec::new(),
                    };
                    let seq = compiler.trait_source(tile, source);
                    let mut deps = std::mem::take(&mut compiler.deps);
                    let fallback = compiler.fallback;
                    deps.sort_unstable();
                    deps.dedup();
                    programs.push((slot, seq, fallback, deps));
                }
            }
            // c-269: with fonts, a text tile's width/height are the engine's laid-out
            // text size (TileText::MakeNode). Route them through the MenuInstance
            // fallback whenever string/font/wrap traits change.
            if env.text_size(1.0, " ", 0.0, 0.0).is_some() {
                for tile in 0..parts.main_tile_count {
                    if !parts.tiles[tile].kind.eq_ignore_ascii_case("text") { continue; }
                    let inputs: Vec<u32> = ["string", "font", "wrapwidth", "wraplines"]
                        .iter().map(|name| slots.get_or_create(tile, name)).collect();
                    for name in ["width", "height"] {
                        let slot = slots.get_or_create(tile, name);
                        if let Some(program) = programs.iter_mut().find(|program| program.0 == slot) {
                            program.2 = true;
                            program.3.extend(inputs.iter().copied());
                            program.3.sort_unstable();
                            program.3.dedup();
                        } else {
                            programs.push((slot, 0, true, inputs.clone()));
                        }
                    }
                }
            }
            let slot_count = slots.tile.len();
            let lookup = |maps: &[std::collections::BTreeMap<String, MenuValue>]| -> Vec<Option<MenuValue>> {
                (0..slot_count)
                    .map(|slot| maps[slots.tile[slot] as usize].get(&*slots.name[slot]).cloned())
                    .collect()
            };
            let base = lookup(parts.base_values);
            let runtime = lookup(parts.runtime_values);
            let value = lookup(parts.current_values);
            let main = parts.main_tile_count;
            let tile_kind: Vec<DrawKind> = parts.tiles[..main].iter().map(|tile| DrawKind::of(&tile.kind)).collect();
            let tile_parent: Vec<Option<usize>> = parts.tiles[..main].iter().map(|tile| tile.parent).collect();
            (main, tile_kind, tile_parent, base, runtime, value)
        };

        let slot_count = slots.tile.len();
        let mut state = vec![SlotState::Plain; slot_count];
        let mut indegree = vec![0u32; slot_count];
        let mut counts = vec![0u32; slot_count + 1];
        for (slot, seq, fallback, deps) in &programs {
            state[*slot as usize] = if *fallback { SlotState::Fallback } else { SlotState::Compiled(*seq) };
            indegree[*slot as usize] = deps.len() as u32;
            for dep in deps {
                counts[*dep as usize + 1] += 1;
            }
        }
        for at in 1..counts.len() {
            counts[at] += counts[at - 1];
        }
        let dep_start = counts.clone();
        let mut fill = counts;
        let mut dep_list = vec![0u32; *dep_start.last().unwrap_or(&0) as usize];
        for (slot, _, _, deps) in &programs {
            for dep in deps {
                dep_list[fill[*dep as usize] as usize] = *slot;
                fill[*dep as usize] += 1;
            }
        }
        // Kahn: rank = topological position; what remains sits on or behind a cycle.
        let mut rank = vec![NO_INDEX; slot_count];
        let mut queue: Vec<u32> = (0..slot_count as u32).filter(|&slot| indegree[slot as usize] == 0).collect();
        let mut cursor = 0;
        while cursor < queue.len() {
            let slot = queue[cursor] as usize;
            rank[slot] = cursor as u32;
            cursor += 1;
            for at in dep_start[slot]..dep_start[slot + 1] {
                let dependent = dep_list[at as usize] as usize;
                indegree[dependent] -= 1;
                if indegree[dependent] == 0 {
                    queue.push(dependent as u32);
                }
            }
        }
        let mut next_rank = cursor as u32;
        for slot in 0..slot_count {
            if rank[slot] == NO_INDEX {
                rank[slot] = next_rank;
                next_rank += 1;
                state[slot] = SlotState::Fallback;
            }
        }

        let mut draw_bits = vec![0u8; slot_count];
        let mut draw_slots = Vec::with_capacity(main_tile_count);
        for tile in 0..main_tile_count {
            let mut fields = [0u32; FIELD_COUNT];
            for (field, name) in FIELD_NAMES.iter().enumerate() {
                let slot = slots.find(tile, name).expect("draw field slot created above");
                fields[field] = slot;
                draw_bits[slot as usize] |= DRAW_SELF;
                if matches!(field, F_X | F_Y | F_VISIBLE | F_LOCUS) {
                    draw_bits[slot as usize] |= DRAW_INHERIT;
                }
            }
            draw_slots.push(fields);
        }
        // Preorder over the main tree: parents are always rebuilt before children.
        let mut children = vec![Vec::new(); main_tile_count];
        let mut roots = Vec::new();
        for (tile, parent) in tile_parent.iter().enumerate() {
            match parent {
                Some(parent) if *parent < main_tile_count => children[*parent].push(tile as u32),
                _ => roots.push(tile as u32),
            }
        }
        let mut order = Vec::with_capacity(main_tile_count);
        let mut stack: Vec<u32> = roots.into_iter().rev().collect();
        while let Some(tile) = stack.pop() {
            order.push(tile);
            stack.extend(children[tile as usize].iter().rev().copied());
        }

        let mut retained = RetainedMenu {
            menu,
            main_tile_count,
            slots,
            base,
            runtime,
            value,
            state,
            rank,
            dep_start,
            dep_list,
            queued: vec![false; slot_count],
            heap: BinaryHeap::with_capacity(slot_count + 16),
            unsynced: Vec::with_capacity(slot_count),
            unsynced_flag: vec![false; slot_count],
            draw_bits,
            consts,
            steps,
            seqs,
            tile_kind,
            tile_parent,
            draw_slots,
            order,
            items: Vec::new(),
            item_dirty: vec![false; main_tile_count],
            inherit_dirty: vec![false; main_tile_count],
            inherit_pending: vec![false; main_tile_count],
            any_dirty: false,
            changed: Vec::with_capacity(main_tile_count),
            refreshed: Vec::with_capacity(slot_count),
            caches: RefCell::new(Caches { paths: PtrCache::new(PATH_CACHE_SIZE), names: PtrCache::new(NAME_CACHE_SIZE) }),
            stats: RetainedStats::default(),
        };

        // Every compiled slot must reproduce the evaluator's fixed point exactly.
        let mut mismatched = 0;
        for slot in 0..slot_count {
            if let SlotState::Compiled(seq) = retained.state[slot] {
                if retained.runtime[slot].is_some() {
                    continue;
                }
                let computed = retained.compute(seq, slot);
                if computed != retained.value[slot] {
                    retained.state[slot] = SlotState::Fallback;
                    mismatched += 1;
                }
            }
        }
        retained.items = (0..main_tile_count).map(|tile| DrawItem::empty(retained.tile_kind[tile])).collect();
        for at in 0..retained.order.len() {
            let tile = retained.order[at] as usize;
            retained.rebuild_item(tile);
        }
        retained.changed.clear();
        let compiled = retained.state.iter().filter(|state| matches!(state, SlotState::Compiled(_))).count();
        let fallback = retained.state.iter().filter(|state| **state == SlotState::Fallback).count();
        retained.stats = RetainedStats {
            tiles: main_tile_count,
            slots: slot_count,
            compiled_slots: compiled,
            fallback_slots: fallback,
            mismatched_at_load: mismatched,
            steps: retained.steps.len(),
            ..RetainedStats::default()
        };
        retained
    }

    pub fn items(&self) -> &[DrawItem] {
        &self.items
    }
    /// Tile indices whose draw item changed in the last `update` (or `sync_reference`).
    pub fn changed_items(&self) -> &[u32] {
        &self.changed
    }
    pub fn stats(&self) -> RetainedStats {
        self.stats
    }
    /// The owned evaluator. Its values are current only after `sync_reference`.
    pub fn menu(&self) -> &MenuInstance {
        &self.menu
    }
    /// Give the evaluator back with every pending write replayed into it (call
    /// `evaluate` on it afterwards); used when the environment changes.
    pub fn into_menu(mut self) -> MenuInstance {
        self.replay_unsynced();
        self.menu
    }

    /// Propagate this frame's writes and rebuild changed draw items. Returns the
    /// number of changed items. `env` is only used if a fallback slot is reached.
    pub fn update(&mut self, env: &dyn MenuEnvironment) -> usize {
        self.changed.clear();
        let mut evaluated = 0usize;
        let mut needs_fallback = false;
        while let Some(Reverse(key)) = self.heap.pop() {
            let slot = (key & 0xffff_ffff) as usize;
            self.queued[slot] = false;
            evaluated += 1;
            if self.runtime[slot].is_some() {
                continue;
            }
            match self.state[slot] {
                SlotState::Plain => {}
                SlotState::Fallback => needs_fallback = true,
                SlotState::Compiled(seq) => {
                    let computed = self.compute(seq, slot);
                    if computed != self.value[slot] {
                        self.value[slot] = computed;
                        self.value_changed(slot as u32);
                    }
                }
            }
        }
        if needs_fallback {
            self.fallback(env);
        }
        self.rebuild_dirty();
        self.stats.last_evaluated_slots = evaluated;
        self.stats.last_changed_items = self.changed.len();
        self.changed.len()
    }

    /// Replay pending writes into the owned `MenuInstance`, run its
    /// `evaluate_incremental` and adopt its values (debug/bench cross-check;
    /// `update` does this by itself whenever a fallback slot is touched).
    pub fn sync_reference(&mut self, env: &dyn MenuEnvironment) -> usize {
        self.changed.clear();
        self.fallback(env);
        self.rebuild_dirty();
        self.changed.len()
    }

    fn compute(&self, seq: u32, slot: usize) -> Option<MenuValue> {
        let prior = &self.base[slot];
        match self.run_seq(seq, prior.clone()) {
            Some(value) => Some(value),
            None => prior.clone(),
        }
    }

    fn value_changed(&mut self, slot: u32) {
        let slot = slot as usize;
        for at in self.dep_start[slot]..self.dep_start[slot + 1] {
            let dependent = self.dep_list[at as usize] as usize;
            if !self.queued[dependent] {
                self.queued[dependent] = true;
                self.heap.push(Reverse((u64::from(self.rank[dependent]) << 32) | dependent as u64));
            }
        }
        self.mark_draw(slot);
    }
    fn mark_draw(&mut self, slot: usize) {
        let bits = self.draw_bits[slot];
        if bits != 0 {
            let tile = self.slots.tile[slot] as usize;
            if bits & DRAW_SELF != 0 {
                self.item_dirty[tile] = true;
            }
            if bits & DRAW_INHERIT != 0 {
                self.inherit_dirty[tile] = true;
            }
            self.any_dirty = true;
        }
    }

    fn replay_unsynced(&mut self) {
        for at in 0..self.unsynced.len() {
            let slot = self.unsynced[at] as usize;
            self.unsynced_flag[slot] = false;
            if let Some(value) = &self.runtime[slot] {
                let tile = self.slots.tile[slot] as usize;
                let _ = self.menu.set_trait_index(tile, &self.slots.name[slot], value.clone());
            }
        }
        self.unsynced.clear();
    }

    fn fallback(&mut self, env: &dyn MenuEnvironment) {
        self.replay_unsynced();
        self.menu.evaluate_incremental(env);
        self.stats.fallback_runs += 1;
        self.refreshed.clear();
        {
            let parts = self.menu.retained_parts();
            for &tile in self.menu.last_evaluated_indices() {
                let Some(slots) = self.slots.per_tile.get(tile) else { continue };
                for &slot in slots {
                    let fresh = parts.current_values[tile].get(&*self.slots.name[slot as usize]);
                    if fresh != self.value[slot as usize].as_ref() {
                        self.value[slot as usize] = fresh.cloned();
                        self.refreshed.push(slot);
                    }
                }
            }
        }
        for at in 0..self.refreshed.len() {
            let slot = self.refreshed[at] as usize;
            self.mark_draw(slot);
        }
    }

    fn rebuild_dirty(&mut self) {
        if !self.any_dirty {
            return;
        }
        self.any_dirty = false;
        for at in 0..self.order.len() {
            let tile = self.order[at] as usize;
            let parent_pending = self.tile_parent[tile].map_or(false, |parent| parent < self.main_tile_count && self.inherit_pending[parent]);
            self.inherit_pending[tile] = self.inherit_dirty[tile] || parent_pending;
            if (self.item_dirty[tile] || parent_pending) && self.rebuild_item(tile) {
                self.changed.push(tile as u32);
            }
        }
        for at in 0..self.order.len() {
            let tile = self.order[at] as usize;
            self.item_dirty[tile] = false;
            self.inherit_dirty[tile] = false;
            self.inherit_pending[tile] = false;
        }
    }

    fn rebuild_item(&mut self, tile: usize) -> bool {
        let len = self.main_tile_count;
        let values = &self.value;
        let draw_slots = &self.draw_slots;
        let tile_parent = &self.tile_parent;
        let parent = |at: usize| tile_parent[at];
        let number = |at: usize, field: usize| number_of(values[draw_slots[at][field] as usize].as_ref());
        let visible = chain_visible(tile, len, parent, number);
        let position = chain_position(tile, len, parent, number);
        let fields = &draw_slots[tile];
        fill_item(&mut self.items[tile], self.tile_kind[tile], visible, position, |field| {
            values[fields[field] as usize].as_ref()
        })
    }

    // ------------------------------------------------------------ interpreter

    fn run_seq(&self, seq: u32, initial: Option<MenuValue>) -> Option<MenuValue> {
        let Seq { start, len } = self.seqs[seq as usize];
        let mut current = initial;
        let mut previous_was_copy = false;
        for step in &self.steps[start as usize..(start + len) as usize] {
            match *step {
                Step::Set(constant) => {
                    current = Some(self.consts[constant as usize].clone());
                    previous_was_copy = false;
                }
                Step::ResetCopy => previous_was_copy = false,
                Step::Apply { op, arg, is_copy } => {
                    current = self.apply(op, arg, current, previous_was_copy);
                    previous_was_copy = is_copy;
                }
            }
        }
        current
    }

    fn operand(&self, arg: Operand) -> Option<MenuValue> {
        match arg {
            Operand::Null => None,
            Operand::Const(constant) => Some(self.consts[constant as usize].clone()),
            Operand::Slot(slot, default) => match &self.value[slot as usize] {
                Some(value) => Some(value.clone()),
                None => match default {
                    ReadDefault::None => None,
                    ReadDefault::Zero => Some(MenuValue::Number(0.0)),
                    ReadDefault::One => Some(MenuValue::Number(1.0)),
                    ReadDefault::FilenameOf(filename) => Some(
                        self.value[filename as usize].clone().unwrap_or_else(|| MenuValue::Text(String::new())),
                    ),
                },
            },
            Operand::Nested(seq) => self.run_seq(seq, None),
        }
    }

    /// `apply_operator`, branch for branch.
    fn apply(&self, op: Op, arg: Operand, current: Option<MenuValue>, previous_was_copy: bool) -> Option<MenuValue> {
        match op {
            Op::Abs | Op::Ceil | Op::Floor | Op::Round => {
                let mut current = current;
                let nested = match arg {
                    Operand::Nested(seq) => self.run_seq(seq, None),
                    _ => None,
                };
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
                    return current;
                };
                let result = match op {
                    Op::Abs => number.abs(),
                    Op::Ceil => number.ceil(),
                    Op::Floor => number.floor(),
                    _ => number.round(),
                };
                Some(MenuValue::Number(result))
            }
            Op::OnlyIf | Op::OnlyIfNot => {
                // Engine: the operand is the action's own value (src/trait, literal or a
                // parenthesised nested expression starting from 0), not the running value.
                let condition = self.operand(arg);
                let yes = condition.as_ref().is_some_and(MenuValue::is_true);
                let applies = (op == Op::OnlyIf && yes) || (op == Op::OnlyIfNot && !yes);
                if applies {
                    current
                } else {
                    Some(MenuValue::Number(0.0))
                }
            }
            Op::Not => {
                let input = self.operand(arg).or(current);
                Some(MenuValue::Number(if input.as_ref().is_some_and(MenuValue::is_true) { 0.0 } else { 1.0 }))
            }
            Op::Unsupported => current,
            Op::Copy => {
                let Some(rhs) = self.operand(arg) else { return current };
                if previous_was_copy {
                    if let Some(MenuValue::Text(prefix)) = current {
                        return Some(MenuValue::Text(format!("{prefix}{}", rhs.as_text())));
                    }
                }
                Some(rhs)
            }
            Op::Add => {
                let rhs = self.operand(arg)?;
                match (current.unwrap_or(MenuValue::Number(0.0)), rhs) {
                    (MenuValue::Text(a), MenuValue::Text(b)) => Some(MenuValue::Text(format!("{a}{b}"))),
                    (a, b) => Some(MenuValue::Number(a.as_number()? + b.as_number()?)),
                }
            }
            Op::Sub | Op::Mul | Op::Div | Op::Mod | Op::Min | Op::Max => {
                let rhs = self.operand(arg);
                let left = current.unwrap_or(MenuValue::Number(0.0)).as_number()?;
                let right = rhs?.as_number()?;
                Some(MenuValue::Number(match op {
                    Op::Sub => left - right,
                    Op::Mul => left * right,
                    Op::Div => left / right,
                    Op::Mod => left % right,
                    Op::Min => left.min(right),
                    _ => left.max(right),
                }))
            }
            Op::And | Op::Or => {
                let rhs = self.operand(arg);
                let left = current.as_ref().is_some_and(MenuValue::is_true);
                let right = rhs.as_ref().is_some_and(MenuValue::is_true);
                let result = if op == Op::And { left && right } else { left || right };
                Some(MenuValue::Number(if result { 1.0 } else { 0.0 }))
            }
            Op::Eq | Op::Neq | Op::Lt | Op::Gt | Op::Lte | Op::Gte => {
                let rhs = self.operand(arg);
                let left = current?;
                let right = rhs?;
                let name = match op {
                    Op::Eq => "eq",
                    Op::Neq => "neq",
                    Op::Lt => "lt",
                    Op::Gt => "gt",
                    Op::Lte => "lte",
                    _ => "gte",
                };
                Some(MenuValue::Number(if compare_values(&left, &right, name) { 1.0 } else { 0.0 }))
            }
        }
    }

    // ------------------------------------------------------------ writes

    fn cached_tile(&self, path: &str) -> Option<usize> {
        if let Some(tile) = self.caches.borrow().paths.get(path, NO_INDEX) {
            return (tile != NO_INDEX).then_some(tile as usize);
        }
        let tile = self.menu.tile_index(path);
        self.caches.borrow_mut().paths.insert(path, NO_INDEX, tile.map_or(NO_INDEX, |tile| tile as u32));
        tile
    }
    fn existing_slot(&self, tile: usize, name: &str) -> Option<usize> {
        if let Some(slot) = self.caches.borrow().names.get(name, tile as u32) {
            return Some(slot as usize);
        }
        let slot = self.slots.find(tile, name)?;
        self.caches.borrow_mut().names.insert(name, tile as u32, slot);
        Some(slot as usize)
    }
    fn slot_for_write(&mut self, tile: usize, name: &str) -> usize {
        if let Some(slot) = self.existing_slot(tile, name) {
            return slot;
        }
        // A runtime-only trait nobody reads and nothing draws: plain, no dependents.
        let slot = self.slots.get_or_create(tile, name) as usize;
        self.base.push(None);
        self.runtime.push(None);
        self.value.push(None);
        self.state.push(SlotState::Plain);
        self.rank.push(0);
        let end = *self.dep_start.last().unwrap_or(&0);
        self.dep_start.push(end);
        self.queued.push(false);
        self.unsynced_flag.push(false);
        self.draw_bits.push(0);
        self.caches.borrow_mut().names.insert(name, tile as u32, slot as u32);
        self.stats.slots += 1;
        slot
    }
    fn note_unsynced(&mut self, slot: usize) {
        if !self.unsynced_flag[slot] {
            self.unsynced_flag[slot] = true;
            self.unsynced.push(slot as u32);
        }
    }
    fn write_value(&mut self, tile: usize, name: &str, value: MenuValue) -> bool {
        if tile >= self.main_tile_count {
            return false;
        }
        let slot = self.slot_for_write(tile, name);
        if self.runtime[slot].as_ref() != Some(&value) {
            match (&mut self.runtime[slot], &value) {
                (Some(MenuValue::Text(old)), MenuValue::Text(new)) => old.clone_from(new),
                (target, _) => *target = Some(value.clone()),
            }
            self.note_unsynced(slot);
        }
        if self.value[slot].as_ref() != Some(&value) {
            match (&mut self.value[slot], value) {
                (Some(MenuValue::Text(old)), MenuValue::Text(new)) => old.clone_from(&new),
                (target, value) => *target = Some(value),
            }
            self.value_changed(slot as u32);
        }
        true
    }
    fn write_text(&mut self, tile: usize, name: &str, text: &str) -> bool {
        if tile >= self.main_tile_count {
            return false;
        }
        let slot = self.slot_for_write(tile, name);
        let same = |value: &Option<MenuValue>| matches!(value, Some(MenuValue::Text(old)) if old == text);
        if !same(&self.runtime[slot]) {
            match &mut self.runtime[slot] {
                Some(MenuValue::Text(old)) => {
                    old.clear();
                    old.push_str(text);
                }
                target => *target = Some(MenuValue::Text(text.to_owned())),
            }
            self.note_unsynced(slot);
        }
        if !same(&self.value[slot]) {
            match &mut self.value[slot] {
                Some(MenuValue::Text(old)) => {
                    old.clear();
                    old.push_str(text);
                }
                target => *target = Some(MenuValue::Text(text.to_owned())),
            }
            self.value_changed(slot as u32);
        }
        true
    }
}

impl HudTileWriter for RetainedMenu {
    fn tile_index(&self, path: &str) -> Option<usize> {
        self.cached_tile(path)
    }
    fn set_trait(&mut self, tile_path: &str, trait_name: &str, value: MenuValue) -> bool {
        match self.cached_tile(tile_path) {
            Some(tile) => self.write_value(tile, trait_name, value),
            None => false,
        }
    }
    fn set_trait_index(&mut self, index: usize, trait_name: &str, value: MenuValue) -> bool {
        self.write_value(index, trait_name, value)
    }
    fn set_trait_text(&mut self, tile_path: &str, trait_name: &str, value: &str) -> bool {
        match self.cached_tile(tile_path) {
            Some(tile) => self.write_text(tile, trait_name, value),
            None => false,
        }
    }
    fn set_trait_text_index(&mut self, index: usize, trait_name: &str, value: &str) -> bool {
        self.write_text(index, trait_name, value)
    }
    /// Raw runtime-or-seed value, like `MenuInstance::trait_value`.
    fn trait_value(&self, tile_path: &str, trait_name: &str) -> Option<MenuValue> {
        let tile = self.cached_tile(tile_path)?;
        let slot = self.existing_slot(tile, trait_name)?;
        self.runtime[slot].clone().or_else(|| self.base[slot].clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hud_driver::{
        create_hud, update_hud, update_hud_frame, update_hud_notifications, update_hud_prompt, HudEnv, HudFrame,
        HudInputs, HudMarker, HudMarkerKind, HudNotification,
    };

    const MAIN_XML: &str = r#"<menu name="HUDMainMenu">
  <visible>&false;</visible>
  <alpha><copy src="globals()" trait="hud_alpha"/></alpha>
  <include src="hudtemplates.xml"/>
  <rect name="ReticleCenter"><locus>&true;</locus>
    <x><copy src="screen()" trait="width"/><div>2</div></x>
    <y><copy src="screen()" trait="height"/><div>2</div></y>
  </rect>
  <rect name="Info"><locus>&true;</locus><y>700</y>
    <x><copy src="screen()" trait="width"/><div>2</div></x>
    <_textwidth><copy src="child(justify_center_text)" trait="width"/></_textwidth>
    <hotrect name="justify_center_hotrect"><width>400</width><height>40</height><x>-200</x></hotrect>
  </rect>
  <rect name="QuestAdded"><locus>&true;</locus><x>60</x><y>120</y><width>500</width></rect>
  <rect name="QuestStages"><locus>&true;</locus><x>60</x><y>160</y><width>500</width></rect>
  <rect name="Messages"><locus>&true;</locus><x>40</x><y>40</y><width>600</width>
    <_a><copy src="me()" trait="_b"/><add>0</add></_a>
    <_b><copy src="me()" trait="_a"/></_b>
  </rect>
  <rect name="ActionPoints"><width>360</width><height>60</height></rect>
  <rect name="HitPoints"><width>360</width><height>60</height></rect>
</menu>"#;

    const TEMPLATES_XML: &str = r#"<menu>
<template name="template_reticle_center">
  <image name="reticle_center"><filename>&-sReticleTexture;</filename><width>32</width><height>32</height>
    <x><copy src="me()" trait="width"/><div>-2</div></x><y><copy src="me()" trait="height"/><div>-2</div></y>
    <visible>&false;</visible></image>
</template>
<template name="template_justify_center_text">
  <text name="justify_center_text"><font>2</font><justify>2</justify>
    <width><copy src="parent()" trait="width"/><sub>20</sub></width>
    <x><copy src="parent()" trait="width"/><div>2</div></x>
    <alpha><copy src="globals()" trait="hud_alpha"/><min>255</min></alpha>
    <red><copy src="globals()" trait="hud_red"/></red><green><copy src="globals()" trait="hud_green"/></green><blue>40</blue>
  </text>
</template>
<template name="template_justify_left_text">
  <text name="justify_left_text"><font>1</font><justify>1</justify><visible>&false;</visible><x>40</x>
    <width><copy src="parent()" trait="width"/><sub>40</sub><max>0</max></width>
    <alpha><copy src="globals()" trait="hud_alpha"/></alpha>
    <image name="bullet"><filename>interface\hud\bullet.dds</filename><width>8</width><height>8</height><x>-12</x></image>
  </text>
</template>
<template name="template_checkbox"><image name="checkbox"><filename>interface\hud\checkbox.dds</filename><width>24</width><height>24</height><visible>&false;</visible></image></template>
<template name="template_filled_checkbox"><image name="filled_checkbox"><filename>interface\hud\checkbox_filled.dds</filename><width>24</width><height>24</height><visible>&false;</visible></image></template>
<template name="template_message_bracket"><image name="message_bracket"><filename>interface\hud\bracket.dds</filename><height>48</height><visible>&false;</visible>
  <width><copy src="sibling(justify_left_text)" trait="width"/><add>20</add></width></image></template>
<template name="template_message_icon"><image name="message_icon"><width>32</width><height>32</height><visible>&false;</visible>
  <zoom>100<onlyifnot><copy src="me()" trait="_filename_"/><eq>interface\hud\none.dds</eq></onlyifnot></zoom></image></template>
<template name="template_right_bracket"><image name="right_bracket"><filename>interface\hud\bracket_r.dds</filename><width>16</width><height>60</height></image></template>
<template name="template_left_bracket"><image name="left_bracket"><filename>interface\hud\bracket_l.dds</filename><width>16</width><height>60</height></image></template>
<template name="template_meter_background"><image name="meter_background"><filename>interface\hud\meter_bg.dds</filename><width>240</width><height>16</height></image></template>
<template name="template_justify_right_text"><text name="justify_right_text"><justify>3</justify><font>2</font>
  <string><copy src="parent()" trait="_label"/></string></text></template>
<template name="template_meter">
  <image name="meter"><filename>interface\hud\meter.dds</filename><_totalwidth>240</_totalwidth><_imagewidth>4</_imagewidth><_originalx>100</_originalx>
    <width>240</width><height>16</height><locus>&true;</locus>
    <image name="cap"><filename>interface\hud\meter_cap.dds</filename><width>4</width><height>16</height><x>-4</x></image>
    <image name="fill"><filename>interface\hud\meter_fill.dds</filename>
      <width><copy src="parent()" trait="width"/><sub>4</sub><max>0</max></width>
      <height><copy src="parent()" trait="height"/></height>
      <_jitter><copy src="parent()" trait="width"/><add><rand>3</rand></add></_jitter>
      <x><copy src="me()" trait="_jitter"/><sub><copy src="me()" trait="_jitter"/></sub><add>2</add></x>
      <visible>1<onlyif><copy src="parent()" trait="width"/><gt>0</gt></onlyif></visible>
    </image>
    <text name="label"><string><copy>W=</copy><copy src="parent()" trait="width"/></string><font>3</font><y>-20</y></text>
  </image>
</template>
<template name="template_compass_window">
  <rect name="compass_window"><height>40</height><x>60</x><y>-60</y><locus>&true;</locus>
    <width><copy src="screen()" trait="width"/><div>4</div><round/></width>
    <image name="compass_strip"><filename>interface\hud\compass.dds</filename><height>40</height>
      <width><copy src="parent()" trait="width"/></width>
      <x><copy src="parent()" trait="_stripoffset"/><mul><copy src="parent()" trait="width"/></mul><mul>-1</mul><floor/></x>
      <_absoff><copy src="parent()" trait="width"/><abs>-5000</abs></_absoff>
    </image>
  </rect>
</template>
<template name="template_compass_icon_group"><rect name="compass_icon_group"><locus>&true;</locus><x>0</x><_tint>200</_tint>
  <image name="group_tick"><filename>interface\hud\tick.dds</filename><width>2</width><height>6</height><y>5<copy src="parent()" trait="height"/></y></image></rect></template>
<template name="template_compass_icon_marker">
  <image name="compass_icon"><filename>interface\hud\glow_hud_compass_landmark.dds</filename><width>24</width><height>24</height><visible>&false;</visible><alpha>255</alpha><y>0</y>
    <x><copy src="me()" trait="_heading"/><sub><copy src="me()" trait="width"/><div>2</div></sub></x>
    <red><copy src="parent()" trait="_tint"/></red>
    <zoom>100<onlyif><copy src="me()" trait="_distance"/><lt>2500000</lt></onlyif><max>60</max></zoom>
    <text name="distance_label"><y>26</y>
      <string><copy>d=</copy><copy src="parent()" trait="_distance"/></string>
      <visible><copy src="parent()" trait="visible"/></visible>
      <alpha><copy src="parent()" trait="alpha"/><mul>0.5</mul><round/></alpha>
    </text>
  </image>
</template>
<template name="template_compass_icon_quest">
  <image name="compass_quest"><filename>interface\hud\glow_hud_compass_objective_marker.dds</filename><width>20</width><height>20</height><visible>&false;</visible>
    <x><copy src="me()" trait="_heading"/><sub>10</sub></x>
    <blue><copy src="me()" trait="_distance"/><div>1000</div><min>255</min><floor/></blue>
    <green>255<onlyifnot><copy src="me()" trait="alpha"/><lt>128</lt><and><copy src="me()" trait="visible"/><eq>1</eq></and></onlyifnot></green>
  </image>
</template>
<template name="template_compass_icon_player"><image name="compass_player"><filename>interface\hud\player.dds</filename><width>8</width><height>8</height></image></template>
</menu>"#;

    const GLOBALS_XML: &str = r#"<rect name="globals"><hud_alpha>230</hud_alpha><hud_red>255</hud_red><hud_green>200</hud_green></rect>"#;

    struct TestEnv;
    impl MenuEnvironment for TestEnv {
        fn resolve_game_string(&self, entity: &str) -> Option<String> {
            entity.eq_ignore_ascii_case("-sReticleTexture").then(|| "interface\\hud\\reticle.dds".to_owned())
        }
        fn random_integer(&self, upper_exclusive: u32) -> Option<u32> {
            Some(upper_exclusive / 2)
        }
    }

    fn read(path: &str) -> Option<(Vec<u8>, String)> {
        let text = match path {
            "menus\\main\\hud_main_menu.xml" => MAIN_XML,
            "menus\\prefabs\\hudtemplates.xml" => TEMPLATES_XML,
            "menus\\globals.xml" => GLOBALS_XML,
            _ => return None,
        };
        Some((text.as_bytes().to_vec(), format!("hand-built {path}")))
    }

    fn hud_fixture() -> MenuInstance {
        let mut menu = MenuInstance::load("menus\\main\\hud_main_menu.xml", 1694.0, 960.0, read, &TestEnv)
            .expect("hand-built HUD loads");
        let _ = create_hud(&mut menu, &HudEnv::default());
        update_hud(&mut menu, &HudInputs { health: 100.0, health_max: 100.0, action_points: 70.0, action_points_max: 70.0, action_points_player_vcall_22c: 0 });
        menu
    }

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn below(&mut self, n: u64) -> u64 {
            self.next() % n
        }
        fn range(&mut self, low: f32, high: f32) -> f32 {
            low + (self.below(1_000_000) as f32 / 1_000_000.0) * (high - low)
        }
    }

    fn assert_same(retained: &RetainedMenu, reference: &mut MenuInstance, step: usize) {
        let mut expected = Vec::new();
        build_draw_items(reference.evaluate(&TestEnv), &mut expected);
        let actual = retained.items();
        assert_eq!(actual.len(), expected.len(), "step {step}: item count");
        for (index, (a, e)) in actual.iter().zip(&expected).enumerate() {
            assert_eq!(a, e, "step {step}: tile {index} '{}' differs", reference.evaluated_tiles()[index].path);
        }
    }

    #[test]
    fn load_compiles_and_matches_full_evaluate() {
        let menu = hud_fixture();
        let mut reference = menu.clone();
        let retained = RetainedMenu::new(menu, &TestEnv);
        let stats = retained.stats();
        assert_eq!(stats.mismatched_at_load, 0, "{stats:?}");
        assert!(stats.compiled_slots > 50, "{stats:?}");
        // Two meters' <rand> chains plus the Messages _a/_b cycle stay on the evaluator.
        assert!(stats.fallback_slots >= 4, "{stats:?}");
        assert!(retained.items().len() > 60, "{stats:?}");
        assert_same(&retained, &mut reference, 0);
        let reticle = reference.tile_index("HUDMainMenu/ReticleCenter/reticle_center").expect("reticle");
        assert_eq!(retained.items()[reticle].filename.as_deref(), Some("interface\\hud\\reticle.dds"));
    }

    #[test]
    fn thousand_random_updates_match_full_evaluate_and_rebuild() {
        let menu = hud_fixture();
        let mut reference = menu.clone();
        let mut retained = RetainedMenu::new(menu, &TestEnv);
        let mut rng = Rng(0x5EED_1234_ABCD_9876);
        let prompts = ["Take Stimpak", "Talk Doc Mitchell", "", "Open Footlocker"];
        let mut prompt: Option<&str> = None;
        let mut markers = [HudMarker::default(); 12];
        let mut updated_items = 0usize;
        for step in 1..=1000 {
            match rng.below(10) {
                0..=5 => {
                    let count = rng.below(13) as usize;
                    for marker in markers.iter_mut().take(count) {
                        *marker = HudMarker {
                            position: [rng.range(-3000.0, 3000.0), rng.range(-3000.0, 3000.0), rng.range(-50.0, 50.0)],
                            kind: if rng.below(2) == 0 { HudMarkerKind::Landmark } else { HudMarkerKind::QuestTarget },
                            discovered: rng.below(2) == 0,
                        };
                    }
                    let frame = HudFrame {
                        camera_yaw: rng.range(-7.0, 7.0),
                        player_pos: [rng.range(-100.0, 100.0), rng.range(-100.0, 100.0), 0.0],
                        markers: &markers[..count],
                        messages: &[],
                        prompt,
                        landmark_range_squared: if rng.below(3) == 0 { Some(rng.range(0.0, 9_000_000.0)) } else { None },
                        hud_opacity: rng.range(0.2, 1.0),
                    };
                    update_hud_frame(&mut retained, &frame);
                    update_hud_frame(&mut reference, &frame);
                }
                6 | 7 => {
                    let max = [0.0, 100.0, 120.0][rng.below(3) as usize];
                    let inputs = HudInputs {
                        health: rng.range(-10.0, 150.0),
                        health_max: max,
                        action_points: rng.range(-5.0, 90.0),
                        action_points_max: [0.0, 70.0, 85.0][rng.below(3) as usize],
                        action_points_player_vcall_22c: rng.below(2) as u32,
                    };
                    update_hud(&mut retained, &inputs);
                    update_hud(&mut reference, &inputs);
                }
                8 => {
                    prompt = if rng.below(4) == 0 { None } else { Some(prompts[rng.below(4) as usize]) };
                    update_hud_prompt(&mut retained, prompt);
                    update_hud_prompt(&mut reference, prompt);
                }
                _ => {
                    let message = match rng.below(3) {
                        0 => None,
                        1 => Some(HudNotification::message("Ammo +12", "interface\\hud\\none.dds", 1000)),
                        _ => Some(HudNotification::message("You feel better", "interface\\icons\\stimpak.dds", 1000)),
                    };
                    let quest = match rng.below(4) {
                        0 => None,
                        1 => Some(HudNotification::quest_added("Ain't That a Kick in the Head")),
                        2 => Some(HudNotification::objective("Talk to Sunny Smiles", false)),
                        _ => Some(HudNotification::objective("Talk to Sunny Smiles", true)),
                    };
                    update_hud_notifications(&mut retained, message.as_ref(), quest.as_ref());
                    update_hud_notifications(&mut reference, message.as_ref(), quest.as_ref());
                }
            }
            updated_items += retained.update(&TestEnv);
            assert_same(&retained, &mut reference, step);
        }
        let stats = retained.stats();
        assert!(updated_items > 1000, "updates must actually change the draw list ({updated_items})");
        assert!(stats.fallback_runs > 0, "the <rand> meter chain must exercise the evaluator fallback: {stats:?}");
    }

    #[test]
    fn unchanged_frame_does_no_work_and_cache_survives_dynamic_paths() {
        let menu = hud_fixture();
        let mut retained = RetainedMenu::new(menu, &TestEnv);
        let frame = HudFrame { camera_yaw: 0.3, player_pos: [0.0; 3], markers: &[], messages: &[], prompt: Some("Take"), landmark_range_squared: None, hud_opacity: 1.0 };
        update_hud_frame(&mut retained, &frame);
        retained.update(&TestEnv);
        update_hud_frame(&mut retained, &frame);
        assert_eq!(retained.update(&TestEnv), 0);
        assert_eq!(retained.stats().last_evaluated_slots, 0);
        // Same content through a fresh heap string (different address) still resolves.
        let path = String::from("HUDMainMenu/HitPoints/compass_window");
        assert_eq!(retained.tile_index(&path), retained.menu().tile_index("HUDMainMenu/HitPoints/compass_window"));
        assert!(retained.tile_index(&String::from("HUDMainMenu/NoSuchTile")).is_none());
        assert!(!retained.set_trait(&String::from("HUDMainMenu/NoSuchTile"), "x", MenuValue::Number(1.0)));
    }

    #[test]
    fn host_timing_report() {
        let menu = hud_fixture();
        let mut reference = menu.clone();
        reference.evaluate(&TestEnv);
        let mut retained = RetainedMenu::new(menu, &TestEnv);
        let markers: Vec<HudMarker> = (0..10)
            .map(|i| HudMarker { position: [1000.0 * (i as f32).cos(), 1000.0 * (i as f32).sin(), 0.0], kind: if i % 3 == 0 { HudMarkerKind::QuestTarget } else { HudMarkerKind::Landmark }, discovered: true })
            .collect();
        let frames = 400;
        let started = std::time::Instant::now();
        for f in 0..frames {
            let frame = HudFrame { camera_yaw: f as f32 * 0.01, player_pos: [0.0; 3], markers: &markers, messages: &[], prompt: Some("Take Stimpak"), landmark_range_squared: None, hud_opacity: 1.0 };
            update_hud_frame(&mut retained, &frame);
            retained.update(&TestEnv);
        }
        let retained_us = started.elapsed().as_secs_f64() * 1e6 / frames as f64;
        let started = std::time::Instant::now();
        for f in 0..frames {
            let frame = HudFrame { camera_yaw: f as f32 * 0.01, player_pos: [0.0; 3], markers: &markers, messages: &[], prompt: Some("Take Stimpak"), landmark_range_squared: None, hud_opacity: 1.0 };
            update_hud_frame(&mut reference, &frame);
            reference.evaluate_incremental(&TestEnv);
        }
        let incremental_us = started.elapsed().as_secs_f64() * 1e6 / frames as f64;
        println!("host per turning frame: retained {retained_us:.2} us, MenuInstance incremental {incremental_us:.2} us, stats {:?}", retained.stats());
    }
}
