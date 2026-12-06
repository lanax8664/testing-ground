//! c-188: Gamebryo/Fallout menu runtime, shared by fnv-bake and the Vita app (std only).
/// Convert an original UI texture filename to the canonical key stored in VUI1.
///
/// This deliberately matches the baker's path rules: slash folding, dot-segment
/// collapse, lower-casing, repeated Data/Textures prefix removal, shared-rooting
/// for a bare DDS filename, and a final `textures\\` prefix. Non-DDS paths are
/// not texture keys.
pub fn texture_key(filename: &str) -> Option<String> {
    let raw = filename.trim().trim_matches('"').replace('/', "\\");
    let mut components = Vec::new();
    for component in raw.split('\\') {
        match component {
            "" | "." => {}
            ".." => { components.pop(); }
            value => components.push(value.to_ascii_lowercase()),
        }
    }
    let bare_name = components.len() == 1;
    let mut path = components.join("\\");
    loop {
        if let Some(rest) = path.strip_prefix("data\\textures\\") {
            path = rest.to_owned();
        } else if let Some(rest) = path.strip_prefix("textures\\") {
            path = rest.to_owned();
        } else if let Some(rest) = path.strip_prefix("data\\") {
            path = rest.to_owned();
        } else {
            break;
        }
    }
    if path.is_empty() || !path.ends_with(".dds") {
        return None;
    }
    if bare_name {
        path = format!("interface\\shared\\{path}");
    }
    Some(format!("textures\\{path}"))
}

pub mod menus;
pub mod menus_fix;
pub mod menu_eval;
pub mod list_box; // c-298: original ListBox scroll steps (SetTotalListHeight, ScrollToHighlight)
pub mod text_layout; // c-269: engine text-tile sizes (TileText width/height)
pub mod menu_retained; // c-P1: compiled retained HUD draw list
pub mod hud_driver;
pub mod inventory_driver;
pub mod container_driver;
pub mod barter_driver;
pub mod dialog_driver;
pub mod stats_driver; // c-289: Pip-Boy STATS page (native StatsMenu writes)
pub mod text_edit_driver; // c-298 K1: TextEditMenu (name entry)
pub mod race_sex_driver; // c-298 K3: RaceSexMenu part 1
pub mod tag_skills_driver; // c-357 K1: CharGenMenu tag skills
pub mod love_tester_driver;
pub mod computers_driver; // c-308 L3
pub mod message_driver; // c-308 L7
pub mod hacking_driver; // c-308 L8
pub mod lockpick_driver; // c-308 L9
pub mod sleepwait_driver; // c-308 L10 // c-300: LoveTesterMenu (SPECIAL machine) page/point logic
pub mod quests_driver; // M11: Pip-Boy DATA / Quests page
pub mod gmst;
pub mod icons;

#[cfg(test)]
mod texture_key_tests {
    use super::texture_key;

    #[test]
    fn bare_and_explicit_shared_paths_use_the_baked_vui_key() {
        assert_eq!(
            texture_key("solid.dds").as_deref(),
            Some(r"textures\interface\shared\solid.dds"),
        );
        assert_eq!(
            texture_key(r"Interface\Shared\Background\pipboy.dds").as_deref(),
            Some(r"textures\interface\shared\background\pipboy.dds"),
        );
    }

    #[test]
    fn data_and_textures_prefixes_are_removed_repeatedly() {
        assert_eq!(
            texture_key(r"Data\Textures\Interface\Shared\Background\pipboy.dds").as_deref(),
            Some(r"textures\interface\shared\background\pipboy.dds"),
        );
        assert_eq!(
            texture_key(r"textures\Data\Textures\Interface\HUD\compass.dds").as_deref(),
            Some(r"textures\interface\hud\compass.dds"),
        );
    }
}
pub mod map_driver; // c-318 M4
pub mod map_page_driver; // c-322 N6
