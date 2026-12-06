//! PC snapshot renderer for the retained UI draw list.
//!
//! Reads the same VUI1 texture bundles and VFN1 font atlases used by the Vita
//! HUD renderer. Menu XML remains authoritative; this module only supplies a
//! deterministic snapshot environment and rasterises RetainedMenu::items().

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ui::container_driver::{self, ContainerListSide};
use ui::dialog_driver::{self, DialogView};
use ui::gmst::{GmstMenuEnvironment, GmstView};
use ui::hud_driver::{self, HudEnv, HudInputs};
use ui::inventory_driver::{self, InventoryEntry, InventoryTab, ListRowData};
use ui::menu_eval::{
    EvaluatedTile, MenuEnvironment, MenuInstance, MenuValue, TemplateInstance,
};
use ui::menu_retained::{DrawItem, DrawKind, RetainedMenu};

const SCREEN_W: u32 = 960;
const SCREEN_H: u32 = 544;
const VIRTUAL_H: f32 = 960.0;
const VIRTUAL_W: f32 = VIRTUAL_H * SCREEN_W as f32 / SCREEN_H as f32;
const VIRTUAL_TO_SCREEN: f32 = SCREEN_H as f32 / VIRTUAL_H;
const VUI_HEADER: usize = 44;
const VUI_TILE_ROW: usize = 72;
const VUI_TEXTURE_ROW: usize = 24;
const VFN_HEADER: usize = 28;
const VFN_GLYPH_ROW: usize = 40;
const VFN_GLYPHS: usize = 256;
const DIALOG_SHOT_TOPICS: [&str; 3] = [
    "What makes the surplus ammo inferior?",
    "Do you know anything about the people who attacked…",
    "Goodbye.",
];

#[derive(Clone)]
struct Pixels {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

#[derive(Clone, Copy, Default)]
struct Glyph {
    atlas: i32,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    width: f32,
    height: f32,
    leading: f32,
    spacing: f32,
    top: f32,
}

struct Font {
    line_spacing: f32,
    baseline: f32,
    atlases: Vec<Pixels>,
    glyphs: Vec<Glyph>,
}

struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(bytes: &'a [u8]) -> Self { Self { bytes, at: 0 } }

    fn take(&mut self, len: usize, what: &str) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(len).ok_or_else(|| format!("{what}: offset overflow"))?;
        let slice = self.bytes.get(self.at..end).ok_or_else(|| format!("{what}: truncated"))?;
        self.at = end;
        Ok(slice)
    }

    fn u32(&mut self, what: &str) -> Result<u32, String> {
        let b = self.take(4, what)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i32(&mut self, what: &str) -> Result<i32, String> {
        let b = self.take(4, what)?;
        Ok(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn f32(&mut self, what: &str) -> Result<f32, String> {
        let value = f32::from_bits(self.u32(what)?);
        if !value.is_finite() { return Err(format!("{what}: non-finite value")); }
        Ok(value)
    }
}
struct DialogShotEnvironment<'a> {
    base: &'a dyn MenuEnvironment,
    showing_text: Option<MenuValue>,
    dialog_visible: Option<MenuValue>,
    show_subtitles: Option<MenuValue>,
    template_instances: Vec<TemplateInstance>,
}
impl<'a> DialogShotEnvironment<'a> {
    fn for_topics(base: &'a dyn MenuEnvironment, topics: &[&str]) -> Self {
        let mut template_instances = base.template_instances(dialog_driver::DIALOG_MENU_FILE);
        template_instances.extend(topics.iter().enumerate().map(|(index, _)| TemplateInstance {
            parent_path: dialog_driver::DIALOG_TOPIC_LIST_PATH.to_owned(),
            template_name: dialog_driver::DIALOG_TOPIC_TEMPLATE.to_owned(),
            tile_name: Some(format!("topic_{index}")),
        }));
        Self {
            base,
            showing_text: None,
            dialog_visible: None,
            show_subtitles: None,
            template_instances,
        }
    }
    fn new(base: &'a dyn MenuEnvironment, menu: &MenuInstance, topics: &[&str]) -> Self {
        let mut environment = Self::for_topics(base, topics);
        environment.showing_text = menu.trait_value(dialog_driver::DIALOG_ROOT_PATH, "_ShowingText");
        environment.dialog_visible = menu.trait_value(dialog_driver::DIALOG_ROOT_PATH, "_DialogVisible");
        environment.show_subtitles = menu.trait_value(dialog_driver::DIALOG_ROOT_PATH, "_ShowSubtitles");
        environment
    }
}
impl MenuEnvironment for DialogShotEnvironment<'_> {
    fn text_size(&self, font: f64, text: &str, wrap_width: f64, wrap_lines: f64) -> Option<(f64, f64)> {
        self.base.text_size(font, text, wrap_width, wrap_lines)
    }
    fn resolve_game_string(&self, entity: &str) -> Option<String> {
        self.base.resolve_game_string(entity)
    }
    fn io_trait(&self, trait_name: &str) -> Option<MenuValue> {
        let dialog_value = if trait_name.eq_ignore_ascii_case("_ShowingText") {
            self.showing_text.as_ref()
        } else if trait_name.eq_ignore_ascii_case("_DialogVisible") {
            self.dialog_visible.as_ref()
        } else if trait_name.eq_ignore_ascii_case("_ShowSubtitles") {
            self.show_subtitles.as_ref()
        } else {
            None
        };
        // DialogMenu's runtime flags are ordinary 1/0 tile values (engine truth: != 0).
        dialog_value.and_then(|value| {
            value.as_number().map(|number| {
                MenuValue::Number(if number == 0.0 { 0.0 } else { 1.0 })
            })
        }).or_else(|| self.base.io_trait(trait_name))
    }
    fn screen_trait(&self, trait_name: &str) -> Option<MenuValue> {
        self.base.screen_trait(trait_name)
    }
    fn named_menu_trait(&self, menu_name: &str, trait_name: &str) -> Option<MenuValue> {
        self.base.named_menu_trait(menu_name, trait_name)
    }
    fn random_integer(&self, upper_exclusive: u32) -> Option<u32> {
        self.base.random_integer(upper_exclusive)
    }
    fn template_instances(&self, menu_path: &str) -> Vec<TemplateInstance> {
        if menu_path.eq_ignore_ascii_case(dialog_driver::DIALOG_MENU_FILE) {
            self.template_instances.clone()
        } else {
            self.base.template_instances(menu_path)
        }
    }
}
/// Render one named menu. `ui_dir` is either the baked `ui` directory or the
/// parent output directory containing `ui/`, or the game's Data directory.
/// GMST lookup follows the Vita layout: `gmst.gms1` beside `ui/` or in Data.
pub fn run(kind: &str, ui_dir: &Path, output_png: &Path) -> Result<(), String> {
    // c-269 (I6): "dialog-topics" renders DialogMenu in its topic-list state.
    let (kind, dialog_topics) = if kind == "dialog-topics" { ("dialog", true) } else { (kind, false) };
    let ui_root = resolve_ui_root(ui_dir)?;
    let gmst_path = resolve_gmst_path(&ui_root)?;
    let gmst_storage = fs::read(&gmst_path)
        .map_err(|e| format!("read {}: {e}", gmst_path.display()))?;
    let gmst = GmstView::parse(&gmst_storage)?;
    let base_env = GmstMenuEnvironment { gmst };
    let fonts = load_fonts(&ui_root)?;
    // c-269: engine text-tile sizes from the baked fonts (HUD keeps its code-placed sizes, as on the Vita).
    let shot_fonts = ShotFonts(&fonts);
    let measured_env = ui::text_layout::MeasuredEnvironment { base: &base_env, measure: &shot_fonts };
    let env: &dyn MenuEnvironment = if kind == "hud" { &base_env } else { &measured_env };
    let mut menu = match kind {
        "hud" => MenuInstance::load(
            "menus\\main\\hud_main_menu.xml", f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        "inventory" => MenuInstance::load(
            inventory_driver::INVENTORY_MENU_FILE, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        "dialog" => MenuInstance::load(
            dialog_driver::DIALOG_MENU_FILE, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        "container" => MenuInstance::load(
            container_driver::CONTAINER_MENU_FILE, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        // c-280: Pip-Boy STATS / DATA pages, evaluated from their XML (drivers come next).
        "stats" => MenuInstance::load(
            "menus\\main\\stats_menu.xml", f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        "map" => MenuInstance::load(
            "menus\\main\\map_menu.xml", f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        "start" => MenuInstance::load(
            "menus\\options\\start_menu.xml", f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        // c-359: MessageMenu (FNV_MSG=hex MESG id from msgbuttons.txt; title/body placeholders).
        "message" => MenuInstance::load(
            ui::message_driver::MESSAGE_MENU_FILE, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        // c-363: CharGenMenu tag-skill sheet (K1).
        "tags" => MenuInstance::load(
            "menus\\chargen\\char_gen_menu.xml", f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        // c-355: chargen RaceSexMenu (races from chargen.txt when present).
        "race" => MenuInstance::load(
            "menus\\chargen\\race_sex_menu.xml", f64::from(VIRTUAL_W), f64::from(VIRTUAL_H),
            |path| read_menu_file(&ui_root, path), env,
        )?,
        other => return Err(format!("unknown menu kind {other:?}; expected hud, inventory, dialog, container, or start")),
    };

    match kind {
        "hud" => {
            let env = HudEnv { screen_w: SCREEN_W as f32, screen_h: SCREEN_H as f32, bracket_w: 15, bracket_h: 15 };
            let warnings = hud_driver::create_hud(&mut menu, &env);
            report_warnings("hud", &warnings);
            hud_driver::update_hud(&mut menu, &HudInputs {
                health: 80.0,
                health_max: 100.0,
                action_points: 45.0,
                action_points_max: 100.0,
                action_points_player_vcall_22c: 0,
            });
        }
        "inventory" => {
            let (build, mut warnings) = inventory_driver::create_inventory_menu(&mut menu, env)?;
            if let Err(error) = layout_inventory_tabs(&mut menu, env, &fonts) {
                warnings.push(format!("inventory tabline layout failed: {error}"));
            }
            report_warnings("inventory", &warnings);
            let entries = vec![
                InventoryEntry { name: "9mm Pistol".to_owned(), count: 1, weight: 2.0, value: 45, icon_path: String::new(), category: InventoryTab::Weapons, stats: Default::default() },
                InventoryEntry { name: "Service Rifle".to_owned(), count: 1, weight: 6.0, value: 120, icon_path: String::new(), category: InventoryTab::Weapons, stats: Default::default() },
                InventoryEntry { name: "Cowboy Repeater".to_owned(), count: 1, weight: 4.0, value: 85, icon_path: String::new(), category: InventoryTab::Weapons, stats: Default::default() },
                InventoryEntry { name: "Stimpak".to_owned(), count: 3, weight: 0.1, value: 75, icon_path: String::new(), category: InventoryTab::Aid, stats: Default::default() },
                InventoryEntry { name: "Sunset Sarsaparilla".to_owned(), count: 2, weight: 1.0, value: 10, icon_path: String::new(), category: InventoryTab::Aid, stats: Default::default() },
            ];
            inventory_driver::update_inventory_menu(&mut menu, &entries, &build, 0, InventoryTab::Weapons);
        }
        "dialog" => {
            let (mut build, warnings) = dialog_driver::create_dialog_menu(&mut menu)?;
            report_warnings("dialog", &warnings);
            dialog_driver::update_dialog_menu_with(&mut menu, &mut build, &DialogView {
                speaker_name: "Sunny Smiles",
                speaker_text: if dialog_topics { None } else { Some("Welcome to Goodsprings. Doc Mitchell patched you up after those men left you for dead, so take it easy and come see me at the saloon when you feel up to it.") },
                topics: &DIALOG_SHOT_TOPICS,
                selected: 1,
                showing_text: !dialog_topics,
            }, env)?;
        }
        "container" => {
            let template = container_driver::resolve_container_item_template(&menu, env)?;
            println!("menu-shot: ContainerMenu item template '{template}'");
            let (build, warnings) = container_driver::create_container_menu(&mut menu, &template, env)?;
            report_warnings("container", &warnings);
            container_driver::set_container_title(&mut menu, &build, "Footlocker");
            let player = [
                ListRowData { name: "9mm Pistol", count: 1 },
                ListRowData { name: "Stimpak", count: 3 },
            ];
            let stored = [ListRowData { name: "Bottle Cap", count: 12 }];
            container_driver::update_container_menu(&mut menu, &build, &player, &stored, ContainerListSide::Container, 0);
        }
        "stats" => {
            // c-289: PC preview values (render check only); the Vita passes the player's actor values.
            let names: Vec<String> = fs::read_to_string(ui_root.parent().unwrap_or(&ui_root).join("avnames.txt")).unwrap_or_default()
                .lines().map(|l| l.split('\t').next().unwrap_or("").to_owned()).collect();
            let mut base = vec![0.0f32; 77];
            for v in 5..=11 { base[v] = 5.0; }
            for v in 0x20..=0x2d { base[v] = 15.0; }
            base[0x0c] = 70.0; base[0x10] = 100.0; base[0x18] = 120.0;
            for v in 0x19..=0x1e { base[v] = 100.0; }
            let mut current = base.clone();
            current[0x10] = 63.0; current[0x1b] = 0.0; current[6] = 6.0; current[0x22] = 12.0;
            let inputs = ui::stats_driver::StatsInputs { base: &base, current: &current, level: 2, xp_required: Some(250), av_names: &names, face_effect_active: false };
            let (bindings, warnings) = ui::stats_driver::create_stats_menu(&mut menu, env, &inputs)?;
            if let Some(page) = std::env::var("FNV_STATS_PAGE").ok().and_then(|p| p.parse().ok()) { ui::stats_driver::set_stats_page(&mut menu, &bindings, page); }
            report_warnings("stats", &warnings);
        }
        "race" => {
            let races: Vec<String> = fs::read_to_string(ui_root.parent().unwrap_or(&ui_root).join("chargen.txt")).unwrap_or_default()
                .lines().filter(|l| l.starts_with("race\t")).map(|l| l.rsplit('\t').next().unwrap_or("").to_owned()).collect();
            let presets: Vec<String> = (1..=20).map(|n| n.to_string()).collect();
            let mut b = ui::race_sex_driver::create_race_sex_menu(&mut menu, env, &races, &presets)?;
            ui::race_sex_driver::set_last_list(&mut menu, &mut b, 2);
            ui::race_sex_driver::fit_panel(&mut menu, env, f64::from(VIRTUAL_W), f64::from(VIRTUAL_H));
            let list = std::env::var("FNV_RACE_LIST").ok().and_then(|p| p.parse().ok()).unwrap_or(1);
            for l in 1..=list { ui::race_sex_driver::set_active_list(&mut menu, &mut b, l); }
        }
        "tags" => {
            use ui::tag_skills_driver as tg;
            let text = fs::read_to_string(ui_root.parent().unwrap_or(&ui_root).join("avnames.txt")).unwrap_or_default();
            let names: Vec<String> = text.lines().map(|l| l.split('\t').next().unwrap_or("").to_owned()).collect();
            let mut skills: Vec<(u16, String)> = (32u16..=45).filter(|av| *av != 33).map(|av| (av, names.get(av as usize).cloned().unwrap_or_default())).collect();
            skills.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
            let catalog: tg::TagSkillCatalog<'_> = std::array::from_fn(|i| tg::TagSkillDefinition { actor_value: skills[i].0, name: skills[i].1.as_str() });
            let (b, warnings) = tg::TagSkillsBindings::create(&mut menu, env, &catalog)?;
            report_warnings("tags", &warnings);
            let mut d = tg::TagSkillsDriver::new(&catalog)?;
            d.click_skill(skills[2].0); d.click_skill(skills[6].0);
            let values: [f64; tg::TAG_SKILL_COUNT] = std::array::from_fn(|i| 15.0 + i as f64);
            d.sync_tiles(&mut menu, &b, &values, &[0.0; tg::TAG_SKILL_COUNT])?;
            b.update_highlight(&mut menu, Some(2));
        }
        "message" => {
            let id = std::env::var("FNV_MSG").unwrap_or_else(|_| "0011E661".into()).to_uppercase();
            let labels: Vec<String> = fs::read_to_string(ui_root.parent().unwrap_or(&ui_root).join("msgbuttons.txt")).unwrap_or_default()
                .lines().find(|l| l.starts_with(&id)).map(|l| l.split('\t').skip(2).map(|b| b.split_once(';').map_or(b, |(_, label)| label).to_owned()).collect()).unwrap_or_default();
            let refs: Vec<&str> = labels.iter().map(String::as_str).collect();
            let b = ui::message_driver::create_message_menu(&mut menu, env, "Title", "Message body text for the layout check.", &refs)?;
            if std::env::var_os("FNV_MSG_DEBUG").is_some() { for t in menu.evaluate(env) { if t.path.contains("MM_Button") || t.path.contains("Bracket") || t.path.ends_with("MM_MainRect") || t.path.ends_with("MessageText") { eprintln!("{} y={:?} h={:?} _y={:?} w={:?}", t.path, t.y, t.height, t.traits.get("_y"), t.width); } } }
            if let (Some(list), Some(&(_, _tile))) = (menu.tile_index(ui::message_driver::BUTTON_LIST_PATH), ui::message_driver::button_tiles(&b).first()) {
                let _ = menu.set_trait_index(list, "_enabled", MenuValue::Number(1.0));
            }
        }
        "map" => {}
        "start" => {
            populate_start_menu(&mut menu, env, gmst, &fonts)?;
            // c-277: the selected row is shown by the list box highlight (as the Vita app does).
            let tiles = menu.evaluate(env).to_vec();
            let find = |name: &str| tiles.iter().position(|t| t.name.as_deref().is_some_and(|n| n.eq_ignore_ascii_case(name)));
            if let (Some(container), Some(row), Some(scrollbar)) = (find("main_container"), find("main_option_1"), find("lb_scrollbar")) {
                let number = |i: usize, k: &str| tiles[i].traits.get(k).and_then(MenuValue::as_number).unwrap_or(0.0);
                let _ = menu.set_trait_index(scrollbar, "_number_of_items", MenuValue::Number(7.0));
                let _ = menu.set_trait_index(container, "_enabled", MenuValue::Number(1.0));
                let _ = menu.set_trait_index(container, "_highlight_y", MenuValue::Number(number(row, "y")));
                let _ = menu.set_trait_index(container, "_selected_height", MenuValue::Number(number(row, "height")));
            }
        }
        _ => unreachable!(),
    }
    let retained = if kind == "dialog" {
        let dialog_env = DialogShotEnvironment::new(env, &menu, &DIALOG_SHOT_TOPICS);
        RetainedMenu::new(menu, &dialog_env)
    } else {
        RetainedMenu::new(menu, env)
    };
    let textures = load_textures(&ui_root, kind)?;
    let background = if kind == "start" {
        load_main_menu_background(&ui_root)?
    } else { 
        // c-269: in-game menus over a mid-grey backdrop so translucent art (the
        // dialogue band, list fills) is visible in the shot.
        Some(Pixels { width: 1, height: 1, rgba: vec![64, 64, 64, 255] })
     };
    let missing = retained.items().iter()
        .filter(|item| item.visible && item.kind == DrawKind::Image)
        .filter_map(|item| item.filename.as_deref())
        .filter(|path| !textures.contains_key(&normalize_asset_path(path)))
        .collect::<Vec<_>>();
    if !missing.is_empty() {
        let mut unique = missing;
        unique.sort_unstable();
        unique.dedup();
        eprintln!("menu-shot: {} visible image texture(s) not present in the supplied VUI1 bundles", unique.len());
        for path in unique.iter().take(12) { eprintln!("  {path}"); }
    }
    if std::env::var_os("FNV_MENU_DUMP").is_some() { for (i, item) in retained.items().iter().enumerate() { eprintln!("item {i}: {item:?}"); } }
    if matches!(kind, "inventory" | "stats" | "map") { set_pipboy_page_map(); }
    let image = rasterize(retained.items(), &textures, &fonts, SCREEN_W, SCREEN_H, background.as_ref());
    if let Some(parent) = output_png.parent() {
        if !parent.as_os_str().is_empty() { fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?; }
    }
    write_png_rgba(output_png, SCREEN_W, SCREEN_H, &image)?;
    println!("menu-shot: {} menu draw items -> {}", retained.items().len(), output_png.display());
    Ok(())
}
fn load_main_menu_background(ui_root: &Path) -> Result<Option<Pixels>, String> {
    let path = ui_root.join("loadscreen_textures.bin");
    let bytes = match fs::read(&path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            eprintln!("menu-shot: {} missing; StartMenu background omitted (run fnv-bake loadscreen-textures)", path.display());
            return Ok(None);
        }
        Err(error) => return Err(format!("read {}: {error}", path.display())),
    };
    let background = main_menu_background_from_lst1(&bytes)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if background.is_none() {
        eprintln!("menu-shot: no decoded main-interface background in {}; rerun fnv-bake loadscreen-textures", path.display());
    }
    Ok(background)
}
fn main_menu_background_from_lst1(bytes: &[u8]) -> Result<Option<Pixels>, String> {
    let table = crate::loadscreen_textures::decode_lst1(bytes)?;
    let texture = table.textures.into_iter().find(|texture| {
        let path = texture.path.replace('/', "\\").to_ascii_lowercase();
        path.starts_with("textures\\interface\\main\\")
            && path.ends_with(".dds")
            && texture.width != 0
            && texture.height != 0
            && !texture.rgba.is_empty()
    });
    Ok(texture.map(|texture| Pixels {
        width: texture.width,
        height: texture.height,
        rgba: texture.rgba,
    }))
}
fn resolve_ui_root(input: &Path) -> Result<PathBuf, String> {
    if input.join("menus").is_dir() { return Ok(input.to_path_buf()); }
    if input.join("ui").join("menus").is_dir() { return Ok(input.join("ui")); }
    Err(format!("{} contains neither menus/ nor ui/menus/", input.display()))
}
fn resolve_gmst_path(ui_root: &Path) -> Result<PathBuf, String> {
    let direct = ui_root.join("gmst.gms1");
    let sibling = ui_root.parent().map(|parent| parent.join("gmst.gms1"));
    let root_is_ui = ui_root.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.eq_ignore_ascii_case("ui"));

    // TitleMenuView::load receives the Data root and reads Data/gmst.gms1.
    // When the resolved menu root is Data/ui, use that same sibling first.
    if root_is_ui {
        if let Some(path) = sibling.as_ref().filter(|path| path.is_file()) {
            return Ok(path.clone());
        }
    }
    if direct.is_file() {
        return Ok(direct);
    }
    if let Some(path) = sibling.filter(|path| path.is_file()) {
        return Ok(path);
    }
    let sibling_label = ui_root.parent()
        .map(|parent| parent.join("gmst.gms1").display().to_string())
        .unwrap_or_else(|| "<no parent directory>".to_owned());
    Err(format!(
        "gmst.gms1 not found; checked {} and {}",
        ui_root.join("gmst.gms1").display(),
        sibling_label,
    ))
}
fn read_menu_file(root: &Path, requested: &str) -> Option<(Vec<u8>, String)> {
    let normalized = requested.replace('\\', "/");
    let mut parts = Vec::new();
    for part in normalized.split('/') {
        match part {
            "" | "." => {}
            ".." => return None,
            value => parts.push(value),
        }
    }
    let mut path = root.to_path_buf();
    for part in parts {
        path.push(part);
    }
    let resolved = if path.is_file() { path } else { find_case_insensitive(root, &normalized)? };
    let bytes = fs::read(&resolved).ok()?;
    Some((bytes, resolved.display().to_string()))
}

fn find_case_insensitive(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut current = root.to_path_buf();
    let portable = relative.replace('\\', "/");
    for component in portable.split('/').filter(|part| !part.is_empty() && *part != ".") {
        if component == ".." { return None; }
        let entry = fs::read_dir(&current).ok()?.filter_map(Result::ok)
            .find(|entry| entry.file_name().to_str().is_some_and(|name| name.eq_ignore_ascii_case(component)))?;
        current = entry.path();
    }
    current.is_file().then_some(current)
}

fn report_warnings(label: &str, warnings: &[String]) {
    for warning in warnings { eprintln!("menu-shot: {label}: {warning}"); }
}

fn populate_start_menu(
    menu: &mut MenuInstance,
    env: &dyn MenuEnvironment,
    gmst: GmstView<'_>,
    fonts: &[Option<Font>],
) -> Result<(), String> {
    const LABELS: [&str; 7] = ["sContinue", "sNew", "sLoad", "sSettings", "sCrew", "sDownloads", "sExit"];
    let labels = LABELS.iter().map(|name| {
        gmst.get_string(name).map(str::to_owned)
            .ok_or_else(|| format!("missing start-menu string GameSetting {name}"))
    }).collect::<Result<Vec<_>, _>>()?;
    if !menu.template_names().any(|name| name.eq_ignore_ascii_case("lb_item_template")) {
        return Err("start menu is missing native lb_item_template".to_owned());
    }
    let initial = menu.evaluate(env).to_vec();
    let (_, parent_path) = find_named_tile(&initial, "main_container")
        .ok_or_else(|| "start menu is missing native main_container tile".to_owned())?;
    let mut roots = Vec::with_capacity(labels.len());
    for index in 0..labels.len() {
        let row_name = format!("main_option_{index}");
        roots.push(menu.add_template_instance(&parent_path, "lb_item_template", Some(row_name.as_str()))?);
    }
    let rows = menu.evaluate(env).to_vec();
    for (index, (root_index, label)) in roots.iter().copied().zip(labels.iter()).enumerate() {
        let text_index = rows.iter().enumerate().find(|(tile_index, tile)| {
            tile.kind.eq_ignore_ascii_case("text") && is_descendant(&rows, *tile_index, root_index)
        }).map(|(tile_index, _)| tile_index)
            .ok_or_else(|| format!("lb_item_template row {index} has no text tile"))?;
        let row_height = trait_number(&rows[root_index], "height")
            .filter(|height| *height > 1.0)
            .or_else(|| trait_number(&rows[text_index], "height").filter(|height| *height > 1.0))
            .or_else(|| {
                let font = trait_number(&rows[text_index], "font").unwrap_or(1.0).trunc().clamp(1.0, 9.0) as usize;
                fonts.get(font - 1).and_then(Option::as_ref).map(|font| font.line_spacing)
            })
            .filter(|height| height.is_finite() && *height > 1.0)
            .ok_or_else(|| format!("lb_item_template row {index} has no positive row height or baked font metrics"))?;
        if trait_number(&rows[text_index], "height").filter(|height| *height > 1.0).is_none() {
            let _ = menu.set_trait_index(text_index, "height", MenuValue::Number(f64::from(row_height)));
        }
        if trait_number(&rows[root_index], "height").filter(|height| *height > 1.0).is_none() {
            let _ = menu.set_trait_index(root_index, "height", MenuValue::Number(f64::from(row_height)));
        }
        let base_y = trait_number(&rows[root_index], "y").unwrap_or(0.0);
        if !menu.set_trait_index(root_index, "y", MenuValue::Number(f64::from(base_y + row_height * index as f32))) {
            return Err(format!("could not position main-menu row {index}"));
        }
        if !menu.set_trait_text_index(text_index, "string", label) {
            return Err(format!("could not set main-menu row {index} text"));
        }
    }
    for (name, visible) in [
        ("main_container", true), ("main_title", true), ("options_container", false),
        ("saveload_container", false), ("confirm_container", false),
    ] {
        let (index, _) = find_named_tile(&rows, name).ok_or_else(|| format!("start menu is missing native {name} tile"))?;
        let (visible_value, alpha) = if visible { (1.0, 255.0) } else { (0.0, 0.0) };
        for (trait_name, value) in [("visible", visible_value), ("_alpha", alpha), ("alpha", alpha)] {
            if !menu.set_trait_index(index, trait_name, MenuValue::Number(value)) {
                return Err(format!("could not set {trait_name} on {name}"));
            }
        }
    }
    Ok(())
}

fn find_named_tile(tiles: &[EvaluatedTile], wanted: &str) -> Option<(usize, String)> {
    tiles.iter().enumerate().find_map(|(index, tile)| {
        tile.name.as_deref().filter(|name| name.eq_ignore_ascii_case(wanted))
            .map(|_| (index, tile.path.clone()))
    })
}

fn is_descendant(tiles: &[EvaluatedTile], index: usize, ancestor: usize) -> bool {
    let mut at = Some(index);
    let mut remaining = tiles.len();
    while let Some(index) = at {
        if index >= tiles.len() || remaining == 0 { return false; }
        if index == ancestor { return true; }
        at = tiles[index].parent_index;
        remaining -= 1;
    }
    false
}

fn trait_number(tile: &EvaluatedTile, name: &str) -> Option<f32> {
    let value = tile.traits.get(name)?.as_number()? as f32;
    value.is_finite().then_some(value)
}

fn load_textures(root: &Path, kind: &str) -> Result<HashMap<String, Pixels>, String> {
    // Hud::load_with_vuis tries the shared pair as a unit. Any read/parse
    // failure retries the gameplay HUD bundle alone, so mirror that fallback
    // instead of deciding from file existence only.
    let mut textures = match load_texture_bundles(root, &["start_menu.vui", "hud_main_menu.vui"]) {
        Ok(textures) => textures,
        Err(error) => {
            eprintln!("menu-shot: StartMenu VUI load failed: {error}; trying gameplay HUD VUI1 only");
            load_texture_bundles(root, &["hud_main_menu.vui"])?
        }
    };
    // Append only the VUI1 bundle owned by this menu after the shared HUD pair.
    // Inventory icons come from IIC1, but inventory_menu.vui also owns XML
    // image assets such as the Pip-Boy background, dividers, and markers.
    let extra = match kind {
        "inventory" => Some("inventory_menu.vui"),
        "dialog" => Some("dialog_menu.vui"),
        "stats" => Some("stats_menu.vui"),
        "map" => Some("map_menu.vui"),
        "container" => Some("container_menu.vui"),
        "race" => Some("race_sex_menu.vui"),
        "tags" => Some("char_gen_menu.vui"),
        "message" => Some("message_menu.vui"),
        _ => None,
    };
    if let Some(name) = extra {
        for (path, pixels) in load_texture_bundles(root, &[name])? {
            // Shared Hud::texture_index is checked before the dynamic view
            // bindings, so a duplicate shared key must retain its first image.
            textures.entry(path).or_insert(pixels);
        }
    }
    Ok(textures)
}

fn load_texture_bundles(root: &Path, names: &[&str]) -> Result<HashMap<String, Pixels>, String> {
    let mut textures = HashMap::new();
    for name in names {
        let path = root.join(*name);
        let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
        let entries = parse_vui1(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        for (name, pixels) in entries {
            if !name.is_empty() {
                textures.entry(normalize_asset_path(&name)).or_insert(pixels);
            }
        }
    }
    Ok(textures)
}

fn load_fonts(root: &Path) -> Result<Vec<Option<Font>>, String> {
    let mut fonts = Vec::with_capacity(9);
    for index in 1..=9 {
        let path = root.join(format!("font_{index}.vfn"));
        if path.is_file() {
            let bytes = fs::read(&path).map_err(|e| format!("read {}: {e}", path.display()))?;
            fonts.push(Some(parse_vfn1(&bytes)?));
        } else {
            eprintln!("menu-shot: {} missing; text using font slot {} will be skipped", path.display(), index);
            fonts.push(None);
        }
    }
    Ok(fonts)
}

fn parse_vui1(bytes: &[u8]) -> Result<Vec<(String, Pixels)>, String> {
    if bytes.len() < VUI_HEADER { return Err("VUI1: truncated header".to_owned()); }
    if &bytes[..4] != b"VUI1" { return Err("VUI1: bad magic".to_owned()); }
    let u16_at = |offset: usize| u16::from_le_bytes([bytes[offset], bytes[offset + 1]]);
    let u32_at = |offset: usize| u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]]);
    if u16_at(4) != 1 || usize::from(u16_at(6)) != VUI_HEADER { return Err("VUI1: unsupported version/header size".to_owned()); }
    let tile_count = u32_at(16) as usize;
    let texture_count = u32_at(20) as usize;
    let tile_offset = u32_at(24) as usize;
    let texture_offset = u32_at(28) as usize;
    let strings_offset = u32_at(32) as usize;
    let pixel_offset = u32_at(36) as usize;
    if u32_at(40) as usize != bytes.len() { return Err("VUI1: total_len mismatch".to_owned()); }
    checked_slice(bytes, tile_offset, tile_count.checked_mul(VUI_TILE_ROW).ok_or("VUI1: tile table overflow")?, "tile table")?;
    let table = checked_slice(bytes, texture_offset, texture_count.checked_mul(VUI_TEXTURE_ROW).ok_or("VUI1: texture table overflow")?, "texture table")?;
    let mut result = Vec::with_capacity(texture_count);
    for row_index in 0..texture_count {
        let row = &table[row_index * VUI_TEXTURE_ROW..(row_index + 1) * VUI_TEXTURE_ROW];
        let read = |offset: usize| u32::from_le_bytes([row[offset], row[offset + 1], row[offset + 2], row[offset + 3]]);
        let width = read(0);
        let height = read(4);
        let data_offset = read(8) as usize;
        let data_len = read(12) as usize;
        let name_offset = read(16) as usize;
        let name_len = read(20) as usize;
        let expected = (width as usize).checked_mul(height as usize).and_then(|v| v.checked_mul(4))
            .ok_or_else(|| format!("VUI1 texture {row_index}: pixel size overflow"))?;
        if width == 0 || height == 0 || data_len != expected { return Err(format!("VUI1 texture {row_index}: invalid dimensions/pixel length")); }
        if data_offset < pixel_offset { return Err(format!("VUI1 texture {row_index}: pixel payload precedes pixel-data offset")); }
        let rgba = checked_slice(bytes, data_offset, data_len, "texture pixels")?.to_vec();
        let name = if name_len == 0 { String::new() } else {
            if name_offset < strings_offset { return Err(format!("VUI1 texture {row_index}: path precedes string pool")); }
            String::from_utf8(checked_slice(bytes, name_offset, name_len, "texture path")?.to_vec())
                .map_err(|_| format!("VUI1 texture {row_index}: path is not UTF-8"))?.trim_end_matches('\0').to_owned()
        };
        result.push((name, Pixels { width, height, rgba }));
    }
    Ok(result)
}

fn checked_slice<'a>(bytes: &'a [u8], offset: usize, len: usize, what: &str) -> Result<&'a [u8], String> {
    let end = offset.checked_add(len).ok_or_else(|| format!("{what}: range overflow"))?;
    bytes.get(offset..end).ok_or_else(|| format!("{what}: range {offset}..{end} exceeds {} bytes", bytes.len()))
}

fn parse_vfn1(bytes: &[u8]) -> Result<Font, String> {
    if bytes.len() < VFN_HEADER { return Err("VFN1: truncated header".to_owned()); }
    let mut reader = Reader::new(bytes);
    if reader.take(4, "VFN1 magic")? != b"VFN1" { return Err("VFN1: bad magic".to_owned()); }
    if reader.u32("VFN1 version")? != 1 { return Err("VFN1: unsupported version".to_owned()); }
    let atlas_count = reader.u32("VFN1 atlas count")? as usize;
    if atlas_count > 8 { return Err(format!("VFN1: atlas count {atlas_count} exceeds eight")); }
    let _font_height = reader.f32("VFN1 font height")?;
    let line_spacing = reader.f32("VFN1 line spacing")?;
    let baseline = reader.f32("VFN1 baseline")?;
    let _max_drop = reader.f32("VFN1 max drop")?;
    let mut atlases = Vec::with_capacity(atlas_count);
    for index in 0..atlas_count {
        let width = reader.u32("VFN1 atlas width")?;
        let height = reader.u32("VFN1 atlas height")?;
        let len = (width as usize).checked_mul(height as usize).and_then(|v| v.checked_mul(4))
            .ok_or_else(|| format!("VFN1 atlas {index}: size overflow"))?;
        if width == 0 || height == 0 { return Err(format!("VFN1 atlas {index}: zero dimension")); }
        atlases.push(Pixels { width, height, rgba: reader.take(len, "VFN1 atlas RGBA")?.to_vec() });
    }
    let mut glyphs = Vec::with_capacity(VFN_GLYPHS);
    for index in 0..VFN_GLYPHS {
        let start = reader.at;
        let atlas = reader.i32("VFN1 glyph atlas")?;
        let x = reader.u32("VFN1 glyph x")?;
        let y = reader.u32("VFN1 glyph y")?;
        let w = reader.u32("VFN1 glyph width pixels")?;
        let h = reader.u32("VFN1 glyph height pixels")?;
        let width = reader.f32("VFN1 glyph width metric")?;
        let height = reader.f32("VFN1 glyph height metric")?;
        let leading = reader.f32("VFN1 glyph leading edge")?;
        let spacing = reader.f32("VFN1 glyph spacing")?;
        let top = reader.f32("VFN1 glyph top edge")?;
        if reader.at - start != VFN_GLYPH_ROW { return Err(format!("VFN1 glyph {index}: bad record size")); }
        if atlas < -1 { return Err(format!("VFN1 glyph {index}: invalid atlas index {atlas}")); }
        if atlas >= 0 {
            let texture = atlases.get(atlas as usize).ok_or_else(|| format!("VFN1 glyph {index}: atlas index out of range"))?;
            if x.checked_add(w).map_or(true, |right| right > texture.width) || y.checked_add(h).map_or(true, |bottom| bottom > texture.height) {
                return Err(format!("VFN1 glyph {index}: atlas rectangle out of bounds"));
            }
        }
        glyphs.push(Glyph { atlas, x, y, w, h, width, height, leading, spacing, top });
    }
    if reader.at != bytes.len() { return Err(format!("VFN1: {} trailing bytes", bytes.len() - reader.at)); }
    Ok(Font { line_spacing, baseline, atlases, glyphs })
}

fn normalize_asset_path(path: &str) -> String {
    ui::texture_key(path).unwrap_or_default()
}
fn rasterize(
    items: &[DrawItem], textures: &HashMap<String, Pixels>, fonts: &[Option<Font>],
    width: u32, height: u32, background: Option<&Pixels>,
) -> Vec<u8> {
    let mut output = vec![0u8; width as usize * height as usize * 4];
    for pixel in output.chunks_exact_mut(4) { pixel[3] = 255; }
    if let Some(background) = background {
        draw_pixels(
            &mut output, width, height, background, 0, 0, background.width, background.height,
            0.0, 0.0, width as f32, height as f32, [255; 3], 255.0,
        );
    }
    for item in items {
        if !item.visible || !item.alpha.is_finite() || item.alpha <= 0.0 { continue; }
        match item.kind {
            DrawKind::Image => {
                let Some(name) = item.filename.as_deref() else { continue; };
                let Some(texture) = textures.get(&normalize_asset_path(name)) else { continue; };
                let (w, h) = ui::menu_retained::image_draw_size(item.width, item.height, item.zoom, (texture.width as f32, texture.height as f32));
                let (w, h) = (w * map_scale(), h * map_scale());
                draw_pixels(&mut output, width, height, texture, 0, 0, texture.width, texture.height,
                    virtual_x(item.x), item.y * map_scale(), w, h, item.rgb, item.alpha);
            }
            DrawKind::Text => {
                let Some(text) = item.text.as_deref() else { continue; };
                let Some(font) = fonts.get(item.font.saturating_sub(1) as usize).and_then(Option::as_ref) else { continue; };
                // c-269: wrap like Font::PrepText at the tile's wrapwidth.
                let wrapped = item.wrap_width.and_then(|wrap| ui::text_layout::wrap_text(&ShotFonts(fonts), item.font, text, wrap));
                let text = wrapped.as_deref().unwrap_or(text);
                draw_text(&mut output, width, height, font, item, text);
            }
            DrawKind::Other => {}
        }
    }
    output
}

thread_local! {
    /// c-269: (pixels per interface unit, x offset) — the interface mapping by default;
    /// the Pip-Boy page uses the Vita app's page mapping (hud_menu.rs pipboy_to_screen).
    static PAGE_MAP: std::cell::Cell<(f32, f32)> = const { std::cell::Cell::new((VIRTUAL_TO_SCREEN, SCREEN_W as f32 * 0.5 - VIRTUAL_W * 0.5 * VIRTUAL_TO_SCREEN)) };
}
fn map_scale() -> f32 { PAGE_MAP.with(|map| map.get().0) }
fn virtual_x(x: f32) -> f32 { PAGE_MAP.with(|map| { let (scale, offset) = map.get(); offset + x * scale }) }
/// CHOICE (not proven, matches the Vita app): Pip-Boy page 1024 x 768 fills the height, centred.
fn set_pipboy_page_map() {
    let scale = SCREEN_H as f32 / 768.0;
    PAGE_MAP.with(|map| map.set((scale, (SCREEN_W as f32 - 1024.0 * scale) * 0.5)));
}

fn draw_text(output: &mut [u8], width: u32, height: u32, font: &Font, item: &DrawItem, text: &str) {
    let dpi = ui::text_layout::UI_TEXT_DPI;
    let mut line_y = item.y;
    for line in text.split('\n') {
        let measured = measure_line(font, line) * dpi;
        let measured_i = measured as i32;
        let align = match item.justify { 2 => -((measured_i / 2) as f32), 4 => -(measured_i as f32), _ => 0.0 };
        let mut pen_x = item.x + align;
        let baseline = line_y + font.baseline * dpi;
        for ch in line.chars() {
            if ch == '\t' {
                let remainder = pen_x.rem_euclid(75.0);
                pen_x += if remainder == 0.0 { 75.0 } else { 75.0 - remainder };
                continue;
            }
            let code = if (ch as u32) <= 0xff { ch as usize } else { b'?' as usize };
            let glyph = font.glyphs[code];
            pen_x += glyph.leading * dpi;
            if glyph.atlas >= 0 && glyph.w != 0 && glyph.h != 0 {
                if let Some(atlas) = font.atlases.get(glyph.atlas as usize) {
                    draw_pixels(output, width, height, atlas, glyph.x, glyph.y, glyph.w, glyph.h,
                        virtual_x(pen_x), (baseline - glyph.top * dpi) * map_scale(),
                        glyph.width * dpi * map_scale(), glyph.height * dpi * map_scale(),
                        item.rgb, item.alpha);
                }
            }
            let spacing = if glyph.width > 0.0 { glyph.spacing } else { 0.0 };
            pen_x += (glyph.width as f64 + spacing as f64) as f32 * dpi;
        }
        // c-269: engine pitch = base line + GetLinePadding (ui::text_layout).
        line_y += ui::text_layout::line_pitch(item.font, font.baseline * dpi);
    }
}

/// c-269: VFN1 metrics for the engine text layout (ui::text_layout).
struct ShotFonts<'a>(&'a [Option<Font>]);
impl ui::text_layout::TextMeasure for ShotFonts<'_> {
    fn advance(&self, font: u8, code: u8) -> Option<f32> {
        let font = self.0.get(usize::from(font).checked_sub(1)?)?.as_ref()?;
        let glyph = font.glyphs.get(usize::from(code))?;
        Some((glyph.width + glyph.spacing) * ui::text_layout::UI_TEXT_DPI)
    }
    fn tallest_glyph(&self, font: u8) -> Option<f32> {
        let font = self.0.get(usize::from(font).checked_sub(1)?)?.as_ref()?;
        Some(font.glyphs.iter().map(|glyph| glyph.height).fold(0.0f32, f32::max) * ui::text_layout::UI_TEXT_DPI)
    }
    fn base_line(&self, font: u8) -> Option<f32> {
        Some(self.0.get(usize::from(font).checked_sub(1)?)?.as_ref()?.baseline * ui::text_layout::UI_TEXT_DPI)
    }
}

fn measure_line(font: &Font, line: &str) -> f32 {
    let mut width = 0.0f32;
    for ch in line.chars() {
        if ch == '\t' {
            let remainder = width.rem_euclid(75.0);
            width += if remainder == 0.0 { 75.0 } else { 75.0 - remainder };
            continue;
        }
        let code = if (ch as u32) <= 0xff { ch as usize } else { b'?' as usize };
        let glyph = font.glyphs[code];
        // Font::PrepText measures with per-glyph CRT truncation; leading-edge
        // offsets are applied only while drawing, not while centering.
        width += ((glyph.width as f64 + glyph.spacing as f64).trunc() as i32) as f32;
    }
    width
}
/// Apply the same measured-font tab layout used by InventoryMenuView on Vita.
/// XML font indices are one-based; VFN1 stores the corresponding atlases in
/// zero-based order.
fn layout_inventory_tabs(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
    fonts: &[Option<Font>],
) -> Result<(), String> {
    let evaluated = menu.evaluate(environment).to_vec();
    let tab_prefix = format!("{}/", inventory_driver::INVENTORY_TABLINE_PATH);
    let font_index = evaluated
        .iter()
        .find(|tile| {
            tile.kind.eq_ignore_ascii_case("text")
                && tile.path.starts_with(&tab_prefix)
                && tile.string.as_ref().map(MenuValue::as_text).as_deref()
                    == Some(InventoryTab::Weapons.label())
        })
        .and_then(|tile| tile.traits.get("font"))
        .and_then(MenuValue::as_number)
        .unwrap_or(1.0)
        .trunc()
        .clamp(1.0, 9.0) as usize;
    let font = fonts
        .get(font_index - 1)
        .and_then(Option::as_ref)
        .ok_or_else(|| format!("inventory tab font {font_index} is missing from VFN1 assets"))?;
    inventory_driver::layout_tabline(
        menu,
        inventory_driver::INVENTORY_TABLINE_PATH,
        &inventory_driver::INVENTORY_TAB_LABELS,
        &|label| measure_line(font, label),
    )
}
#[allow(clippy::too_many_arguments)]
fn draw_pixels(
    output: &mut [u8], screen_w: u32, screen_h: u32, source: &Pixels,
    src_x: u32, src_y: u32, src_w: u32, src_h: u32,
    dst_x: f32, dst_y: f32, dst_w: f32, dst_h: f32,
    tint: [u8; 3], alpha: f32,
) {
    if src_w == 0 || src_h == 0 || dst_w <= 0.0 || dst_h <= 0.0 || !dst_x.is_finite() || !dst_y.is_finite() || !dst_w.is_finite() || !dst_h.is_finite() { return; }
    // GL rasterises fragments at pixel centres. These integer bounds include
    // exactly the samples in [left, right) x [top, bottom), even for fractional
    // menu positions and widths.
    let left = (dst_x - 0.5).ceil().max(0.0).min(screen_w as f32) as u32;
    let top = (dst_y - 0.5).ceil().max(0.0).min(screen_h as f32) as u32;
    let right = (dst_x + dst_w - 0.5).ceil().max(0.0).min(screen_w as f32) as u32;
    let bottom = (dst_y + dst_h - 0.5).ceil().max(0.0).min(screen_h as f32) as u32;
    let opacity = (alpha.clamp(0.0, 255.0) as u8) as f32 / 255.0;
    if opacity == 0.0 { return; }
    for y in top..bottom {
        let v = (((y as f32 + 0.5 - dst_y) / dst_h) * src_h as f32).floor().clamp(0.0, (src_h - 1) as f32) as u32;
        for x in left..right {
            let u = (((x as f32 + 0.5 - dst_x) / dst_w) * src_w as f32).floor().clamp(0.0, (src_w - 1) as f32) as u32;
            let sx = src_x + u;
            let sy = src_y + v;
            if sx >= source.width || sy >= source.height { continue; }
            let si = (sy as usize * source.width as usize + sx as usize) * 4;
            let di = (y as usize * screen_w as usize + x as usize) * 4;
            let src_a = source.rgba[si + 3] as f32 / 255.0 * opacity;
            let dst_a = output[di + 3] as f32 / 255.0;
            let out_a = src_a + dst_a * (1.0 - src_a);
            if out_a <= 0.0 { continue; }
            for channel in 0..3 {
                let src = source.rgba[si + channel] as f32 * tint[channel] as f32 / 255.0;
                let dst = output[di + channel] as f32;
                output[di + channel] = ((src * src_a + dst * dst_a * (1.0 - src_a)) / out_a).round().clamp(0.0, 255.0) as u8;
            }
            output[di + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
        }
    }
}

fn write_png_rgba(path: &Path, width: u32, height: u32, rgba: &[u8]) -> Result<(), String> {
    let expected = width as usize * height as usize * 4;
    if rgba.len() != expected { return Err(format!("PNG: got {} RGBA bytes, expected {expected}", rgba.len())); }
    let mut raw = Vec::with_capacity((width as usize * 4 + 1) * height as usize);
    let stride = width as usize * 4;
    for row in rgba.chunks_exact(stride) { raw.push(0); raw.extend_from_slice(row); }
    let mut zlib = vec![0x78, 0x01];
    let mut cursor = 0usize;
    while cursor < raw.len() {
        let count = (raw.len() - cursor).min(65_535);
        let final_block = cursor + count == raw.len();
        zlib.push(if final_block { 1 } else { 0 });
        let len = count as u16;
        zlib.extend_from_slice(&len.to_le_bytes());
        zlib.extend_from_slice(&(!len).to_le_bytes());
        zlib.extend_from_slice(&raw[cursor..cursor + count]);
        cursor += count;
    }
    let mut a = 1u32;
    let mut b = 0u32;
    for byte in &raw { a = (a + u32::from(*byte)) % 65_521; b = (b + a) % 65_521; }
    zlib.extend_from_slice(&((b << 16) | a).to_be_bytes());
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &ihdr);
    png_chunk(&mut png, b"IDAT", &zlib);
    png_chunk(&mut png, b"IEND", &[]);
    fs::write(path, png).map_err(|e| format!("write {}: {e}", path.display()))
}

fn png_chunk(output: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    output.extend_from_slice(&(data.len() as u32).to_be_bytes());
    output.extend_from_slice(kind);
    output.extend_from_slice(data);
    let mut crc = 0xffff_ffffu32;
    for byte in kind.iter().chain(data) {
        crc ^= u32::from(*byte);
        for _ in 0..8 { crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 }; }
    }
    output.extend_from_slice(&(!crc).to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_vui1_fixture(names: [&[u8]; 2], colors: [[u8; 4]; 2]) -> Vec<u8> {
        let tile_offset = VUI_HEADER;
        let texture_offset = tile_offset + 2 * VUI_TILE_ROW;
        let strings_offset = texture_offset + 2 * VUI_TEXTURE_ROW;
        let strings_len = names.iter().map(|name| name.len()).sum::<usize>();
        let pixel_offset = (strings_offset + strings_len + 3) & !3;
        let total_len = pixel_offset + 8;
        let mut bytes = Vec::with_capacity(total_len);
        bytes.extend_from_slice(b"VUI1");
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&(VUI_HEADER as u16).to_le_bytes());
        bytes.extend_from_slice(&SCREEN_W.to_le_bytes());
        bytes.extend_from_slice(&SCREEN_H.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&2u32.to_le_bytes());
        bytes.extend_from_slice(&(tile_offset as u32).to_le_bytes());
        bytes.extend_from_slice(&(texture_offset as u32).to_le_bytes());
        bytes.extend_from_slice(&(strings_offset as u32).to_le_bytes());
        bytes.extend_from_slice(&(pixel_offset as u32).to_le_bytes());
        bytes.extend_from_slice(&(total_len as u32).to_le_bytes());
        assert_eq!(bytes.len(), VUI_HEADER);
        // Two reserved-layout tile records make this a full table-bearing bundle.
        bytes.resize(texture_offset, 0);
        let mut name_at = strings_offset;
        for (index, name) in names.iter().enumerate() {
            for value in [1u32, 1, (pixel_offset + index * 4) as u32, 4, name_at as u32, name.len() as u32] {
                bytes.extend_from_slice(&value.to_le_bytes());
            }
            name_at += name.len();
        }
        for name in names { bytes.extend_from_slice(name); }
        bytes.resize(pixel_offset, 0);
        for color in colors { bytes.extend_from_slice(&color); }
        assert_eq!(bytes.len(), total_len);
        bytes
    }

    fn write_vui1_two_texture_fixture() -> Vec<u8> {
        write_vui1_fixture(
            [
                &b"textures\\interface\\first.dds"[..],
                &b"textures\\interface\\second.dds"[..],
            ],
            [[12, 34, 56, 255], [90, 120, 150, 255]],
        )
    }

    #[test]
    fn texture_loading_matches_vita_bundle_order_and_excludes_unrelated_vuis() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "fnv-menu-shot-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed),
        ));
        fs::create_dir_all(&root).expect("create temporary UI directory");

        let shared: &[u8] = b"textures\\interface\\shared.dds";
        let start_only: &[u8] = b"textures\\interface\\start-only.dds";
        let hud_only: &[u8] = b"textures\\interface\\hud-only.dds";
        let inventory_only: &[u8] = b"textures\\interface\\inventory-only.dds";
        let dialog_only: &[u8] = b"textures\\interface\\dialog-only.dds";
        let container_only: &[u8] = b"textures\\interface\\container-only.dds";
        let bundle = |second: &[u8], first_color: [u8; 4], second_color: [u8; 4]| {
            write_vui1_fixture([shared, second], [first_color, second_color])
        };
        fs::write(root.join("start_menu.vui"), bundle(start_only, [12, 34, 56, 255], [1, 1, 1, 255])).unwrap();
        fs::write(root.join("hud_main_menu.vui"), bundle(hud_only, [90, 120, 150, 255], [2, 2, 2, 255])).unwrap();
        fs::write(root.join("inventory_menu.vui"), bundle(inventory_only, [3, 3, 3, 255], [4, 4, 4, 255])).unwrap();
        fs::write(root.join("dialog_menu.vui"), bundle(dialog_only, [5, 5, 5, 255], [6, 6, 6, 255])).unwrap();
        fs::write(root.join("container_menu.vui"), bundle(container_only, [7, 7, 7, 255], [8, 8, 8, 255])).unwrap();

        let hud = load_textures(&root, "hud").expect("shared HUD bundles load");
        assert_eq!(hud[&normalize_asset_path("Interface\\shared.dds")].rgba, [12, 34, 56, 255]);
        assert!(hud.contains_key(&normalize_asset_path("Interface\\start-only.dds")));
        assert!(hud.contains_key(&normalize_asset_path("Interface\\hud-only.dds")));
        assert!(!hud.contains_key(&normalize_asset_path("Interface\\inventory-only.dds")));
        assert!(!hud.contains_key(&normalize_asset_path("Interface\\dialog-only.dds")));
        assert!(!hud.contains_key(&normalize_asset_path("Interface\\container-only.dds")));
        let inventory = load_textures(&root, "inventory").expect("inventory appends its own VUI");
        assert!(inventory.contains_key(&normalize_asset_path("Interface\\inventory-only.dds")));
        assert!(!inventory.contains_key(&normalize_asset_path("Interface\\dialog-only.dds")));
        assert!(!inventory.contains_key(&normalize_asset_path("Interface\\container-only.dds")));
        let dialog = load_textures(&root, "dialog").expect("dialog appends its dynamic VUI");
        assert_eq!(dialog[&normalize_asset_path("Interface\\shared.dds")].rgba, [12, 34, 56, 255]);
        assert!(dialog.contains_key(&normalize_asset_path("Interface\\dialog-only.dds")));
        assert!(!dialog.contains_key(&normalize_asset_path("Interface\\container-only.dds")));

        let container = load_textures(&root, "container").expect("container appends its dynamic VUI");
        assert!(container.contains_key(&normalize_asset_path("Interface\\container-only.dds")));
        assert!(!container.contains_key(&normalize_asset_path("Interface\\dialog-only.dds")));

        fs::write(root.join("start_menu.vui"), b"corrupt StartMenu VUI").unwrap();
        let fallback = load_textures(&root, "hud").expect("bad StartMenu bundle falls back to HUD only");
        assert_eq!(fallback[&normalize_asset_path("Interface\\shared.dds")].rgba, [90, 120, 150, 255]);
        assert!(fallback.contains_key(&normalize_asset_path("Interface\\hud-only.dds")));
        assert!(!fallback.contains_key(&normalize_asset_path("Interface\\start-only.dds")));

        fs::remove_dir_all(&root).expect("remove temporary UI directory");
    }

    #[test]
    fn hand_built_two_tile_menu_samples_the_expected_center_pixels() {
        let scale = VIRTUAL_TO_SCREEN;
        let first_x = (100.0 - SCREEN_W as f32 * 0.5) / scale + VIRTUAL_W * 0.5;
        let second_x = (220.0 - SCREEN_W as f32 * 0.5) / scale + VIRTUAL_W * 0.5;
        let y = 100.0 / scale;
        let xml = format!(r#"
            <menu name="TwoTileMenu">
                <image name="first"><x>{first_x}</x><y>{y}</y><width>32</width><height>32</height><filename>Interface\first.dds</filename></image>
                <image name="second"><x>{second_x}</x><y>{y}</y><width>32</width><height>32</height><filename>Interface\second.dds</filename></image>
            </menu>
        "#);
        let menu = MenuInstance::load(
            "two_tile_fixture.xml",
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |requested| (requested == "two_tile_fixture.xml").then(|| (xml.as_bytes().to_vec(), "hand-built two-tile menu".to_owned())),
            &ui::menu_eval::EmptyMenuEnvironment,
        ).expect("fixture XML parses");
        let retained = RetainedMenu::new(menu, &ui::menu_eval::EmptyMenuEnvironment);
        let textures = parse_vui1(&write_vui1_two_texture_fixture()).expect("two-texture VUI1 parses")
            .into_iter().map(|(name, pixels)| (normalize_asset_path(&name), pixels))
            .collect::<HashMap<_, _>>();
        let pixels = rasterize(retained.items(), &textures, &[], SCREEN_W, SCREEN_H, None);
        let sample = |x: usize, y: usize| {
            let at = (y * SCREEN_W as usize + x) * 4;
            [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
        };
        assert_eq!(sample(109, 109), [12, 34, 56, 255]);
        assert_eq!(sample(229, 109), [90, 120, 150, 255]);
    }
    #[test]
    fn start_menu_shot_stretches_lst1_background_before_menu_tiles() {
        let table = crate::loadscreen_textures::LoadScreenTextureTable {
            textures: vec![
                crate::loadscreen_textures::LoadScreenTexture {
                    path: "textures\\interface\\loadscreens\\generic.dds".into(),
                    width: 1,
                    height: 1,
                    rgba: vec![1, 2, 3, 255],
                },
                crate::loadscreen_textures::LoadScreenTexture {
                    path: "textures\\interface\\main\\mainmenu.dds".into(),
                    width: 2,
                    height: 1,
                    rgba: vec![10, 20, 30, 255, 40, 50, 60, 255],
                },
                crate::loadscreen_textures::LoadScreenTexture {
                    path: "textures\\interface\\main\\missing.dds".into(),
                    width: 0,
                    height: 0,
                    rgba: Vec::new(),
                },
            ],
        };
        let lst1 = crate::loadscreen_textures::encode_lst1(&table).expect("encode realistic LST1 table");
        let background = main_menu_background_from_lst1(&lst1)
            .expect("decode LST1").expect("find decoded main-menu background");
        assert_eq!((background.width, background.height), (2, 1));

        let overlay = Pixels { width: 1, height: 1, rgba: vec![200, 10, 20, 255] };
        let textures = HashMap::from([("textures\\interface\\overlay.dds".to_owned(), overlay)]);
        let scale = VIRTUAL_TO_SCREEN;
        let item = DrawItem {
            kind: DrawKind::Image,
            visible: true,
            x: (100.0 - SCREEN_W as f32 * 0.5) / scale + VIRTUAL_W * 0.5,
            y: 100.0 / scale,
            alpha: 255.0,
            rgb: [255; 3],
            width: Some(20.0 / scale),
            height: Some(20.0 / scale),
            zoom: Some(100.0),
            font: 1,
            justify: 1,
            filename: Some("Interface\\overlay.dds".into()),
            text: None,
            wrap_width: None,
        };
        let pixels = rasterize(&[item], &textures, &[], SCREEN_W, SCREEN_H, Some(&background));
        let sample = |x: usize, y: usize| {
            let at = (y * SCREEN_W as usize + x) * 4;
            [pixels[at], pixels[at + 1], pixels[at + 2], pixels[at + 3]]
        };
        assert_eq!(sample(0, 0), [10, 20, 30, 255]);
        assert_eq!(sample((SCREEN_W - 1) as usize, (SCREEN_H - 1) as usize), [40, 50, 60, 255]);
        assert_eq!(sample(110, 110), [200, 10, 20, 255]);
    }
    #[test]
    fn dialog_menu_shot_resolves_io_visibility_and_prefixed_scrollbar() {
        const XML: &str = r#"
<menu name="DialogMenu">
  <_ScrollbarHeight>110</_ScrollbarHeight>
  <_ShowSubtitles>1</_ShowSubtitles>
  <rect name="NOGLOW_BRANCH">
    <image name="DM_TextBackground">
      <filename>textures\menus\test_dialog_background.dds</filename>
      <visible>
        <copy src="io" trait="_ShowingText"/>
        <and src="io" trait="_DialogVisible"/>
        <and src="io" trait="_ShowSubtitles"/>
      </visible>
      <width>500</width><height>150</height>
    </image>
    <text name="DM_SpeakerNameLabel"><width>300</width><height>24</height></text>
    <text name="DM_SpeakerText"><width>300</width><height>24</height></text>
    <hotrect name="DM_TopicList">
      <width>500</width><height>110</height>
      <rect name="lb_highlight_box"><width>500</width><height>22</height></rect>
    </hotrect>
    <image name="DM_ScrollBar"><width>16</width><height>110</height></image>
    <image name="DM_TopBracket">
      <filename>textures\menus\test_dialog_top.dds</filename>
      <visible><copy src="io" trait="_ShowingText"/><and src="io" trait="_DialogVisible"/><and src="io" trait="_ShowSubtitles"/></visible>
      <width>500</width><height>8</height>
    </image>
    <image name="DM_BottomBracket">
      <filename>textures\menus\test_dialog_bottom.dds</filename>
      <visible><copy src="io" trait="_ShowingText"/><and src="io" trait="_DialogVisible"/><and src="io" trait="_ShowSubtitles"/></visible>
      <width>500</width><height>8</height>
    </image>
  </rect>
  <template name="DM_TopicTemplate">
    <hotrect name="DM_Topic">
      <y><copy src="me()" trait="_y"/><add>4</add></y>
      <height>22</height>
      <text name="ListItemText"><string></string></text>
    </hotrect>
  </template>
</menu>
"#;
        let base = ui::menu_eval::EmptyMenuEnvironment;
        let load_env = DialogShotEnvironment::for_topics(&base, &DIALOG_SHOT_TOPICS);
        let mut menu = MenuInstance::load(
            dialog_driver::DIALOG_MENU_FILE,
            f64::from(VIRTUAL_W),
            f64::from(VIRTUAL_H),
            |path| path.eq_ignore_ascii_case(dialog_driver::DIALOG_MENU_FILE)
                .then(|| (XML.as_bytes().to_vec(), "hand-built dialog shot fixture".to_owned())),
            &load_env,
        ).expect("fixture XML parses");
        let (mut build, warnings) = dialog_driver::create_dialog_menu(&mut menu).unwrap();
        assert!(warnings.is_empty(), "dialog bindings should resolve: {warnings:?}");
        dialog_driver::update_dialog_menu(&mut menu, &mut build, &DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: None,
            topics: &DIALOG_SHOT_TOPICS,
            selected: 1,
            showing_text: false,
        }).unwrap();
        let topic_env = DialogShotEnvironment::new(&base, &menu, &DIALOG_SHOT_TOPICS);
        let topic_tiles = menu.evaluate(&topic_env).to_vec();
        let topic_y = build.topic_roots.iter()
            .map(|root| topic_tiles[*root].y.as_ref().and_then(MenuValue::as_number).unwrap())
            .collect::<Vec<_>>();
        assert_eq!(topic_y, vec![4.0, 26.0, 48.0]);
        assert_eq!(menu.trait_value(dialog_driver::DIALOG_TOPIC_LIST_PATH, "_highlight_y")
            .and_then(|value| value.as_number()), Some(26.0));
        dialog_driver::update_dialog_menu(&mut menu, &mut build, &DialogView {
            speaker_name: "Sunny Smiles",
            speaker_text: Some("Welcome to Goodsprings."),
            topics: &[],
            selected: 0,
            showing_text: true,
        }).unwrap();
        let dialog_env = DialogShotEnvironment::new(&base, &menu, &[]);
        let evaluated = menu.evaluate(&dialog_env).to_vec();
        let image_paths = [
            "DialogMenu/NOGLOW_BRANCH/DM_TextBackground",
            "DialogMenu/NOGLOW_BRANCH/DM_TopBracket",
            "DialogMenu/NOGLOW_BRANCH/DM_BottomBracket",
        ];
        let image_indices = image_paths.iter().map(|path| {
            let index = evaluated.iter().position(|tile| tile.path.eq_ignore_ascii_case(path))
                .expect("dialog art tile exists");
            assert_eq!(evaluated[index].visible.as_ref().and_then(MenuValue::as_number), Some(1.0));
            index
        }).collect::<Vec<_>>();
        assert_eq!(menu.trait_value("DialogMenu/NOGLOW_BRANCH/DM_ScrollBar", "y")
            .and_then(|value| value.as_number()), Some(40.0));

        let retained = RetainedMenu::new(menu, &dialog_env);
        for (path, index) in image_paths.iter().zip(image_indices) {
            let item = &retained.items()[index];
            assert!(item.visible, "{path} should be visible in the retained draw list");
            assert!(item.filename.is_some(), "{path} should retain its DDS filename");
        }
    }
    #[test]
    fn inventory_menu_shot_lays_tabs_out_using_the_baked_font_metrics() {
        const XML: &str = r#"
<menu name="InventoryMenu">
  <rect name="GLOW_BRANCH">
    <rect name="IM_Tabline">
      <width>855</width><height>60</height>
      <_buttoncount>0</_buttoncount><_leftlinelength>0</_leftlinelength>
    </rect>
  </rect>
  <template name="TabButtonTemplate">
    <hotrect name="TabButton">
      <width>100</width><height>60</height><_horbuf>35</_horbuf>
      <text name="TabButtonText">
        <font>1</font><string><copy src="parent()" trait="string"/></string>
      </text>
    </hotrect>
  </template>
</menu>
"#;
        let mut menu = MenuInstance::load(
            inventory_driver::INVENTORY_MENU_FILE,
            960.0,
            544.0,
            |path| {
                path.eq_ignore_ascii_case(inventory_driver::INVENTORY_MENU_FILE)
                    .then(|| (XML.as_bytes().to_vec(), "hand-built inventory tab fixture".to_owned()))
            },
            &ui::menu_eval::EmptyMenuEnvironment,
        )
        .expect("fixture XML parses");
        for (slot, (tile_name, label)) in inventory_driver::INVENTORY_TAB_LABELS
            .iter()
            .copied()
            .enumerate()
        {
            let root = menu
                .add_template_instance(
                    inventory_driver::INVENTORY_TABLINE_PATH,
                    inventory_driver::INVENTORY_TAB_TEMPLATE,
                    Some(tile_name),
                )
                .expect("tab template instantiates");
            assert!(menu.set_trait_index(root, "listindex", MenuValue::Number(slot as f64)));
            assert!(menu.set_trait_index(root, "string", MenuValue::Text(label.to_owned())));
        }
        let mut glyphs = vec![Glyph::default(); VFN_GLYPHS];
        for glyph in &mut glyphs {
            glyph.width = 10.0;
        }
        let fonts = vec![Some(Font {
            line_spacing: 12.0,
            baseline: 9.0,
            atlases: Vec::new(),
            glyphs,
        })];
        layout_inventory_tabs(&mut menu, &ui::menu_eval::EmptyMenuEnvironment, &fonts)
            .expect("measured tab layout succeeds");
        let positions: Vec<f64> = inventory_driver::INVENTORY_TAB_LABELS
            .iter()
            .map(|(tile_name, _)| {
                let path = format!("{}/{}", inventory_driver::INVENTORY_TABLINE_PATH, tile_name);
                menu.trait_value(&path, "x").and_then(|v| v.as_number()).unwrap()
            })
            .collect();
        assert_eq!(positions, vec![40.0, 220.0, 400.0, 540.0, 700.0]);
        assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    }
    #[test]
    fn gmst_resolution_matches_vita_data_root_and_resolves_s_continue() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "fnv-menu-shot-gmst-{}-{}",
            std::process::id(),
            NEXT_TEMP.fetch_add(1, Ordering::Relaxed),
        ));
        let data = root.join("Data");
        let ui_root = data.join("ui");
        fs::create_dir_all(ui_root.join("menus")).unwrap();

        let name = b"sContinue";
        let value = b"Continue";
        let mut gms1 = Vec::new();
        gms1.extend_from_slice(b"GMS1");
        gms1.extend_from_slice(&1u16.to_le_bytes());
        gms1.extend_from_slice(&20u16.to_le_bytes());
        gms1.extend_from_slice(&1u32.to_le_bytes());
        gms1.extend_from_slice(&((name.len() + value.len()) as u32).to_le_bytes());
        gms1.extend_from_slice(&0u32.to_le_bytes());
        gms1.extend_from_slice(&(name.len() as u32).to_le_bytes());
        gms1.push(1);
        gms1.extend_from_slice(&[0, 0, 0]);
        gms1.extend_from_slice(&(name.len() as u32).to_le_bytes());
        gms1.extend_from_slice(&(value.len() as u32).to_le_bytes());
        gms1.extend_from_slice(name);
        gms1.extend_from_slice(value);
        fs::write(data.join("gmst.gms1"), &gms1).unwrap();
        // A stale copy inside ui/ must not win over the Vita Data-root table.
        fs::write(ui_root.join("gmst.gms1"), b"not the Data-root table").unwrap();

        let from_ui = resolve_gmst_path(&ui_root).unwrap();
        assert_eq!(from_ui, data.join("gmst.gms1"));
        let from_data = resolve_gmst_path(&data).unwrap();
        assert_eq!(from_data, data.join("gmst.gms1"));
        let storage = fs::read(from_ui).unwrap();
        let gmst = GmstView::parse(&storage).unwrap();
        assert_eq!(gmst.get_string("sContinue"), Some("Continue"));
        let env = GmstMenuEnvironment { gmst };
        assert_eq!(env.resolve_game_string("-sContinue").as_deref(), Some("Continue"));

        fs::remove_dir_all(&root).unwrap();
    }
}
