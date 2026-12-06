//! Saved games in slots, as the original keeps them: an autosave (doors, travel, now and
//! then), a quicksave, and numbered saves the player makes ("Save 12"), each a folder under
//! `ux0:data/newvitas/saves/` holding New Vitas's own save (`save.txt`, [`crate::save`]),
//! NVForever's game (`nvf.json`) and what the load list shows (`info.txt`: who, which level,
//! where, the game's hour, the time played, when it was written).
//!
//! A slot is written whole into `<slot>.tmp/` and only then put in place of the old one, so
//! a save cut short (the battery, a crash) leaves the last good one; a `.tmp` left complete
//! (its `info.txt` is written last) between the two steps is taken up by [`list`].

use std::path::{Path, PathBuf};

/// Which save a slot is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Auto,
    Quick,
    Manual(u32),
}

impl Kind {
    /// The slot's folder name.
    pub fn dir_name(self) -> String {
        match self {
            Kind::Auto => "auto".into(),
            Kind::Quick => "quick".into(),
            Kind::Manual(n) => format!("save{n:04}"),
        }
    }

    /// As the load list names it [as the original's: "Autosave", "Quicksave", "Save 12"].
    pub fn label(self) -> String {
        match self {
            Kind::Auto => "Autosave".into(),
            Kind::Quick => "Quicksave".into(),
            Kind::Manual(n) => format!("Save {n}"),
        }
    }

    fn text(self) -> String {
        match self {
            Kind::Auto => "auto".into(),
            Kind::Quick => "quick".into(),
            Kind::Manual(n) => format!("manual {n}"),
        }
    }

    fn parse(s: &str) -> Option<Kind> {
        let mut f = s.split_whitespace();
        match f.next()? {
            "auto" => Some(Kind::Auto),
            "quick" => Some(Kind::Quick),
            "manual" => Some(Kind::Manual(f.next()?.parse().ok()?)),
            _ => None,
        }
    }
}

/// What the load list shows of a save.
#[derive(Clone, Debug, PartialEq)]
pub struct Meta {
    pub kind: Kind,
    pub name: String,
    pub level: u32,
    pub place: String,
    /// The game's hour (0-24).
    pub hour: f32,
    /// Seconds played.
    pub played: f32,
    /// When it was written (seconds since 1970).
    pub written: u64,
}

impl Meta {
    pub fn to_text(&self) -> String {
        format!(
            "kind {}\nname {}\nlevel {}\nplace {}\nhour {:.3}\nplayed {:.1}\nwritten {}\n",
            self.kind.text(),
            self.name.replace('\n', " "),
            self.level,
            self.place.replace('\n', " "),
            self.hour,
            self.played,
            self.written
        )
    }

    pub fn parse(text: &str) -> Option<Meta> {
        let mut m = Meta { kind: Kind::Auto, name: String::new(), level: 1, place: String::new(), hour: 0.0, played: 0.0, written: 0 };
        let mut kind = None;
        for l in text.lines() {
            let (k, v) = l.split_once(' ').unwrap_or((l, ""));
            match k {
                "kind" => kind = Kind::parse(v),
                "name" => m.name = v.to_string(),
                "level" => m.level = v.parse().unwrap_or(1),
                "place" => m.place = v.to_string(),
                "hour" => m.hour = v.parse().unwrap_or(0.0),
                "played" => m.played = v.parse().unwrap_or(0.0),
                "written" => m.written = v.parse().unwrap_or(0),
                _ => {}
            }
        }
        m.kind = kind?;
        Some(m)
    }

    /// The time played as the list shows it (`12:05` hours and minutes).
    pub fn played_text(&self) -> String {
        let m = (self.played / 60.0) as u64;
        format!("{}:{:02}", m / 60, m % 60)
    }

    /// The game's hour as a clock (`10:15`).
    pub fn hour_text(&self) -> String {
        let h = self.hour.rem_euclid(24.0);
        format!("{:02}:{:02}", h as u32, ((h.fract()) * 60.0) as u32)
    }
}

/// A save on the card.
#[derive(Clone, Debug)]
pub struct Slot {
    pub dir: PathBuf,
    pub meta: Meta,
}

impl Slot {
    /// New Vitas's save in it.
    pub fn save_file(&self) -> PathBuf {
        self.dir.join("save.txt")
    }

    /// NVForever's game in it.
    pub fn game_file(&self) -> PathBuf {
        self.dir.join("nvf.json")
    }
}

/// Seconds since 1970 now (0 when the clock cannot be read).
pub fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// The saves under `root`, the newest first. A slot's `.tmp` left complete (a save cut
/// between its last two steps) takes the slot's place first; one left incomplete goes.
pub fn list(root: &Path) -> Vec<Slot> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let names: Vec<String> = rd.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(str::to_string)).collect();
    for n in names.iter().filter(|n| n.ends_with(".tmp")) {
        let tmp = root.join(n);
        let slot = root.join(n.trim_end_matches(".tmp"));
        if tmp.join("info.txt").exists() && tmp.join("save.txt").exists() {
            let _ = std::fs::remove_dir_all(&slot);
            let _ = std::fs::rename(&tmp, &slot);
        } else {
            let _ = std::fs::remove_dir_all(&tmp);
        }
    }
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<Slot> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| {
            let dir = e.path();
            let meta = Meta::parse(&std::fs::read_to_string(dir.join("info.txt")).ok()?)?;
            dir.join("save.txt").exists().then_some(Slot { dir, meta })
        })
        .collect();
    out.sort_by(|a, b| b.meta.written.cmp(&a.meta.written).then_with(|| b.dir.cmp(&a.dir)));
    out
}

/// The saves the player made (numbered), the newest first: the save page's list under
/// its New Save [NVForever save-load.md: "New Save followed by existing manual saves newest
/// first"].
pub fn manual(root: &Path) -> Vec<Slot> {
    list(root).into_iter().filter(|s| matches!(s.meta.kind, Kind::Manual(_))).collect()
}

/// Deletes a save: its folder, only when it is one of `root`'s slots.
pub fn delete(root: &Path, slot: &Slot) -> std::io::Result<()> {
    if slot.dir.parent() != Some(root) || !slot.dir.join("info.txt").exists() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a save slot"));
    }
    std::fs::remove_dir_all(&slot.dir)
}

/// The number the next numbered save takes.
pub fn next_number(root: &Path) -> u32 {
    list(root).iter().filter_map(|s| if let Kind::Manual(n) = s.meta.kind { Some(n) } else { None }).max().unwrap_or(0) + 1
}

/// Writes a slot: `files` (name, bytes) and then its `info.txt`, into `<slot>.tmp`, put in
/// place of the slot after. Returns the slot's folder.
pub fn write(root: &Path, meta: &Meta, files: &[(&str, &[u8])]) -> std::io::Result<PathBuf> {
    let slot = root.join(meta.kind.dir_name());
    let tmp = root.join(format!("{}.tmp", meta.kind.dir_name()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    for (name, bytes) in files {
        std::fs::write(tmp.join(name), bytes)?;
    }
    std::fs::write(tmp.join("info.txt"), meta.to_text())?;
    if slot.exists() {
        std::fs::remove_dir_all(&slot)?;
    }
    std::fs::rename(&tmp, &slot)?;
    Ok(slot)
}

/// Takes the single save of before the slots (`save.txt` and `nvf_save.json` in `data`)
/// into the autosave slot, once, with `meta` (its kind made Auto). True when taken.
pub fn migrate(root: &Path, data: &Path, meta: Meta) -> bool {
    let (old_save, old_game) = (data.join("save.txt"), data.join("nvf_save.json"));
    if !list(root).is_empty() || !old_save.exists() {
        return false;
    }
    let Ok(save) = std::fs::read(&old_save) else { return false };
    let game = std::fs::read(&old_game).ok();
    let mut files: Vec<(&str, &[u8])> = vec![("save.txt", &save)];
    if let Some(g) = &game {
        files.push(("nvf.json", g));
    }
    let meta = Meta { kind: Kind::Auto, ..meta };
    if write(root, &meta, &files).is_err() {
        return false;
    }
    let _ = std::fs::rename(&old_save, data.join("save_before_slots.txt"));
    if game.is_some() {
        let _ = std::fs::rename(&old_game, data.join("nvf_save_before_slots.json"));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_root(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("nvv_saves_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn meta(kind: Kind, written: u64) -> Meta {
        Meta { kind, name: "Courier".into(), level: 3, place: "Goodsprings".into(), hour: 10.25, played: 3725.0, written }
    }

    #[test]
    fn slots_are_listed_newest_first_and_numbered_on() {
        let root = tmp_root("list");
        write(&root, &meta(Kind::Manual(1), 100), &[("save.txt", b"a"), ("nvf.json", b"{}")]).unwrap();
        write(&root, &meta(Kind::Auto, 300), &[("save.txt", b"b")]).unwrap();
        write(&root, &meta(Kind::Manual(2), 200), &[("save.txt", b"c")]).unwrap();
        let l = list(&root);
        assert_eq!(l.iter().map(|s| s.meta.kind).collect::<Vec<_>>(), vec![Kind::Auto, Kind::Manual(2), Kind::Manual(1)]);
        assert_eq!(next_number(&root), 3);
        assert_eq!(std::fs::read(l[2].game_file()).unwrap(), b"{}");
        // The autosave written again replaces itself.
        write(&root, &meta(Kind::Auto, 400), &[("save.txt", b"d")]).unwrap();
        let l = list(&root);
        assert_eq!(l.len(), 3);
        assert_eq!(std::fs::read(l[0].save_file()).unwrap(), b"d");
        assert_eq!((l[0].meta.played_text(), l[0].meta.hour_text()), ("1:02".to_string(), "10:15".to_string()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_save_cut_short_leaves_the_last_good_one() {
        let root = tmp_root("cut");
        write(&root, &meta(Kind::Quick, 100), &[("save.txt", b"good")]).unwrap();
        // Cut before its info: the half-written one goes, the old one stays.
        std::fs::create_dir_all(root.join("quick.tmp")).unwrap();
        std::fs::write(root.join("quick.tmp").join("save.txt"), b"half").unwrap();
        let l = list(&root);
        assert_eq!(std::fs::read(l[0].save_file()).unwrap(), b"good");
        assert!(!root.join("quick.tmp").exists());
        // Cut after its info, between the swap's two steps: the new one is taken up.
        std::fs::create_dir_all(root.join("quick.tmp")).unwrap();
        std::fs::write(root.join("quick.tmp").join("save.txt"), b"new").unwrap();
        std::fs::write(root.join("quick.tmp").join("info.txt"), meta(Kind::Quick, 200).to_text()).unwrap();
        std::fs::remove_dir_all(root.join("quick")).unwrap();
        let l = list(&root);
        assert_eq!(std::fs::read(l[0].save_file()).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_old_single_save_becomes_the_autosave() {
        let root = tmp_root("mig");
        let data = tmp_root("mig_data");
        std::fs::write(data.join("save.txt"), b"old save").unwrap();
        std::fs::write(data.join("nvf_save.json"), b"{\"g\":1}").unwrap();
        assert!(migrate(&root, &data, meta(Kind::Manual(9), 50)));
        let l = list(&root);
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].meta.kind, Kind::Auto);
        assert_eq!(std::fs::read(l[0].game_file()).unwrap(), b"{\"g\":1}");
        assert!(!data.join("save.txt").exists());
        assert!(!migrate(&root, &data, meta(Kind::Auto, 60)), "once");
        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&data);
    }

    #[test]
    fn the_save_page_lists_numbered_saves_and_deletes_one() {
        let root = std::env::temp_dir().join(format!("nvv_saves_page_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let meta = |kind, written| Meta { kind, name: "Courier".into(), level: 1, place: "Goodsprings".into(), hour: 12.0, played: 60.0, written };
        write(&root, &meta(Kind::Auto, 30), &[("save.txt", b"x")]).unwrap();
        write(&root, &meta(Kind::Manual(1), 10), &[("save.txt", b"x")]).unwrap();
        write(&root, &meta(Kind::Manual(2), 20), &[("save.txt", b"x")]).unwrap();
        let page = manual(&root);
        assert_eq!(page.iter().map(|s| s.meta.kind).collect::<Vec<_>>(), vec![Kind::Manual(2), Kind::Manual(1)], "numbered only, newest first");
        // Overwriting keeps the slot's number.
        write(&root, &meta(Kind::Manual(1), 40), &[("save.txt", b"y")]).unwrap();
        assert_eq!(manual(&root)[0].meta.kind, Kind::Manual(1));
        assert_eq!(next_number(&root), 3);
        delete(&root, &manual(&root)[0]).unwrap();
        assert_eq!(manual(&root).len(), 1);
        assert_eq!(list(&root).len(), 2, "the autosave stays");
        let outside = Slot { dir: std::env::temp_dir(), meta: meta(Kind::Manual(9), 0) };
        assert!(delete(&root, &outside).is_err(), "only a slot of the saves folder");
        let _ = std::fs::remove_dir_all(&root);
    }
}
