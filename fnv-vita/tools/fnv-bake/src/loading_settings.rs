//! Bake the LoadingMenu main-background setting from Fallout_default.ini.
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

const DEFAULT_MAIN_MENU_BACKGROUND: &str = "main_background";

fn main_menu_background_name(default_ini: &[u8]) -> String {
    let text = String::from_utf8_lossy(default_ini);
    let mut in_loading = false;
    let mut configured = None;

    for raw_line in text.lines() {
        let line = raw_line.split(';').next().unwrap_or("");
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_loading = line[1..line.len() - 1]
                .trim()
                .eq_ignore_ascii_case("Loading");
            continue;
        }
        if !in_loading {
            continue;
        }
        let Some((key, raw_value)) = line.split_once('=') else {
            continue;
        };
        if key.trim().eq_ignore_ascii_case("sMainMenuBackground") {
            configured = Some(raw_value.trim().trim_matches('"').trim().to_owned());
        }
    }

    configured.unwrap_or_else(|| DEFAULT_MAIN_MENU_BACKGROUND.to_owned())
}

/// c-292: one `key=value` from `[section]` (case-insensitive, comments stripped).
fn ini_value(ini: &[u8], section: &str, key: &str) -> Option<String> {
    let text = String::from_utf8_lossy(ini);
    let mut inside = false;
    let mut found = None;
    for raw_line in text.lines() {
        let line = raw_line.split(';').next().unwrap_or("").trim();
        if line.starts_with('[') && line.ends_with(']') { inside = line[1..line.len() - 1].trim().eq_ignore_ascii_case(section); continue; }
        if !inside { continue; }
        if let Some((k, v)) = line.split_once('=') { if k.trim().eq_ignore_ascii_case(key) { found = Some(v.trim().trim_matches('"').trim().to_owned()); } }
    }
    found
}

/// Write the one LoadingMenu setting used by the Vita main-menu background.
/// Fallout_default.ini lives beside the game's Data directory and is read-only.
pub fn run(data_dir: &Path, out_dir: &Path) -> Result<(), String> {
    let game_root = data_dir.parent().unwrap_or(data_dir);
    let source = game_root.join("Fallout_default.ini");
    let default_ini = match fs::read(&source) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
        Err(error) => return Err(format!("reading {}: {error}", source.display())),
    };
    let name = main_menu_background_name(&default_ini);
    let text = format!("[Loading]\nsMainMenuBackground={name}\n");
    // c-292: New Game starts the quest named by [General] sCharGenQuest (hex form id; exe default 00014E85).
    let chargen = ini_value(&default_ini, "General", "sCharGenQuest").unwrap_or_else(|| "00014E85".to_owned());
    let text = format!("{text}[General]\nsCharGenQuest={chargen}\n");

    let ui_dir = out_dir.join("ui");
    fs::create_dir_all(&ui_dir)
        .map_err(|error| format!("creating {}: {error}", ui_dir.display()))?;
    let path = ui_dir.join("loading_defaults.ini");
    fs::write(&path, text.as_bytes())
        .map_err(|error| format!("writing {}: {error}", path.display()))?;
    println!("{}: sMainMenuBackground={name} sCharGenQuest={chargen}", path.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_loading_key_and_uses_vanilla_default_when_missing() {
        let realistic_ini = b"\
[General]\n\
sMainMenuBackground=wrong_section\n\
[Display]\n\
iMaxAnisotropy=4\n\
[Loading]\n\
sWelcomeScreen1=loading_screen_legal\n\
SMainMenuBackground = \"owner_background\" ; trailing comment\n\
fLoadingBkgdUpdateInterval=10.0000\n\
[Menu]\n\
sMainMenuBackground=also_wrong_section\n";
        assert_eq!(main_menu_background_name(realistic_ini), "owner_background");

        let no_loading_value = b"[General]\nsMainMenuBackground=wrong\n[Loading]\niMaxScreens=4\n";
        assert_eq!(main_menu_background_name(no_loading_value), "main_background");
    }
}
