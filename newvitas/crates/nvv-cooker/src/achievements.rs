//! The achievements' catalogue (`tools/cook_achievements.py`, here so the cooker needs no
//! Python): their names and descriptions in every language, from the schema Steam keeps for the
//! game in its own folder (`appcache/stats/UserGameStatsSchema_22380.bin`, binary KeyValues),
//! written as `achievements.json` for New Vitas's achievements (`nvv_game::achievements`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Fallout: New Vegas's Steam app.
const APP: &str = "22380";

/// A binary KeyValues value.
enum Value {
    Section(BTreeMap<String, Value>),
    Text(String),
    Int(i32),
}

impl Value {
    fn get(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Section(m) => m.get(key),
            _ => None,
        }
    }

    fn text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }

    fn entries(&self) -> Vec<(&String, &Value)> {
        match self {
            Value::Section(m) => m.iter().collect(),
            _ => Vec::new(),
        }
    }
}

fn read(data: &[u8]) -> Result<Value, String> {
    let mut at = 0;
    section(data, &mut at, true)
}

fn string(data: &[u8], at: &mut usize) -> Result<String, String> {
    let end = data[*at..].iter().position(|&b| b == 0).ok_or("an unended string")? + *at;
    let s = String::from_utf8_lossy(&data[*at..end]).into_owned();
    *at = end + 1;
    Ok(s)
}

fn section(data: &[u8], at: &mut usize, root: bool) -> Result<Value, String> {
    let mut m = BTreeMap::new();
    while *at < data.len() {
        let kind = data[*at];
        *at += 1;
        if kind == 8 {
            return Ok(Value::Section(m));
        }
        let key = string(data, at)?;
        let v = match kind {
            0 => section(data, at, false)?,
            1 => Value::Text(string(data, at)?),
            2 => {
                let b = data.get(*at..*at + 4).ok_or("a cut integer")?;
                *at += 4;
                Value::Int(i32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            }
            k => return Err(format!("an unknown KeyValues type {k} at {}", *at - 1)),
        };
        m.insert(key, v);
    }
    if root {
        Ok(Value::Section(m))
    } else {
        Err("a cut section".into())
    }
}

/// JSON text of `s`.
fn json(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => o += "\\\"",
            '\\' => o += "\\\\",
            '\n' => o += "\\n",
            '\r' => o += "\\r",
            '\t' => o += "\\t",
            c if (c as u32) < 0x20 => o += &format!("\\u{:04x}", c as u32),
            c => o.push(c),
        }
    }
    o.push('"');
    o
}

/// Where Steam keeps the game's stats schema, if it is on this PC.
pub fn schema_file(steam_dirs: &[PathBuf]) -> Option<PathBuf> {
    steam_dirs.iter().map(|s| s.join("appcache").join("stats").join(format!("UserGameStatsSchema_{APP}.bin"))).find(|p| p.is_file())
}

/// Writes `<cooked>/achievements.json` from Steam's schema; a line to report.
pub fn write(schema: &Path, cooked: &Path) -> Result<String, String> {
    let data = std::fs::read(schema).map_err(|e| format!("{}: {e}", schema.display()))?;
    let root = read(&data)?;
    let stats = root.get(APP).and_then(|a| a.get("stats")).ok_or("no stats in the schema")?;
    let mut found: BTreeMap<u32, String> = BTreeMap::new();
    for (_, stat) in stats.entries() {
        if stat.get("type").and_then(Value::text) != Some("ACHIEVEMENTS") {
            continue;
        }
        let Some(bits) = stat.get("bits") else { continue };
        for (_, bit) in bits.entries() {
            let key = bit.get("name").and_then(Value::text).unwrap_or("");
            let Some(n) = key.strip_prefix('A').filter(|d| d.len() == 2).and_then(|d| d.parse::<u32>().ok()) else { continue };
            if found.contains_key(&n) {
                return Err(format!("{key} twice"));
            }
            let display = bit.get("display").ok_or(format!("{key} has no display"))?;
            let langs = |field: &str| -> String {
                let items: Vec<String> = display
                    .get(field)
                    .map(|v| v.entries())
                    .unwrap_or_default()
                    .into_iter()
                    .filter(|(l, _)| l.as_str() != "token")
                    .filter_map(|(l, v)| v.text().map(|t| format!("{}:{}", json(l), json(t))))
                    .collect();
                format!("{{{}}}", items.join(","))
            };
            let hidden = matches!(display.get("hidden"), Some(Value::Int(h)) if *h != 0) || display.get("hidden").and_then(Value::text).is_some_and(|t| t != "0");
            found.insert(n, format!("{{\"key\":{},\"names\":{},\"descriptions\":{},\"hidden\":{hidden}}}", json(key), langs("name"), langs("desc")));
        }
    }
    if found.keys().copied().ne(1..=75) {
        return Err(format!("expected A01 to A75, found {} entries", found.len()));
    }
    let text = format!("{{{}}}", found.iter().map(|(n, v)| format!("\"{n}\":{v}")).collect::<Vec<_>>().join(","));
    let out = cooked.join("achievements.json");
    std::fs::write(&out, text).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(format!("{} achievements -> {}", found.len(), out.display()))
}

/// The numbers `AddAchievement N` a script's text names, in order.
fn achievement_calls(text: &str) -> Vec<u32> {
    let lower = text.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut rest = lower.as_str();
    while let Some(i) = rest.find("addachievement") {
        let after = &rest[i + "addachievement".len()..];
        let digits: String = after.trim_start_matches([' ', '\t']).chars().take_while(char::is_ascii_digit).collect();
        if let Ok(n) = digits.parse() {
            out.push(n);
        }
        rest = after;
    }
    out
}

/// Fallout 3 has no Steam schema in the game's files and its achievements are numbers the
/// scripts give (`AddAchievement N`): the catalogue is made from the plugins' own scripts, each
/// number with the records that give it. CHOICE: the names are the neutral "Achievement N"
/// (the game's files hold no text for them); the app reads only `names`.
pub fn write_from_scripts(data: &Path, plugins: &[&str], cooked: &Path) -> Result<String, String> {
    let mut found: BTreeMap<u32, Vec<String>> = BTreeMap::new();
    for name in plugins {
        let p = fnv_esm::Plugin::open(data.join(name)).map_err(|e| format!("{name}: {e}"))?;
        fnv_esm::raw::visit_records(&p.nodes[1..], &mut |r: &fnv_esm::Record, _stack: &[&fnv_esm::GroupHeader]| {
            let Ok(subs) = r.subrecords() else { return };
            let mut calls = Vec::new();
            for s in subs.iter().filter(|s| &s.sig == b"SCTX") {
                calls.extend(achievement_calls(&String::from_utf8_lossy(&s.data)));
            }
            if calls.is_empty() {
                return;
            }
            let edid = subs.iter().find(|s| &s.sig == b"EDID").map(|s| String::from_utf8_lossy(&s.data).trim_end_matches('\0').to_string());
            let who = edid.unwrap_or_else(|| format!("{}:{:08X}", String::from_utf8_lossy(&r.header.sig), r.header.form_id));
            for n in calls {
                let v = found.entry(n).or_default();
                if !v.contains(&who) {
                    v.push(who.clone());
                }
            }
        });
    }
    if found.is_empty() {
        return Err("no script gives an achievement".into());
    }
    let entries: Vec<String> = found
        .iter()
        .map(|(n, who)| {
            let by: Vec<String> = who.iter().map(|w| json(w)).collect();
            format!("\"{n}\":{{\"names\":{{\"english\":{}}},\"given_by\":[{}]}}", json(&format!("Achievement {n}")), by.join(","))
        })
        .collect();
    let out = cooked.join("achievements.json");
    std::fs::write(&out, format!("{{{}}}", entries.join(","))).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(format!("{} achievements (from the scripts, names CHOICE) -> {}", found.len(), out.display()))
}
