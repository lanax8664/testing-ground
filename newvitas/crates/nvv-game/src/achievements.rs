//! Console-local achievement records. The script VM tracks awards in each save;
//! this file keeps awards across characters and loading older slots.

use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io;
use std::path::Path;

pub const CATALOG_FILE: &str = "achievements.json";

#[derive(Deserialize)]
pub struct Definition {
    names: BTreeMap<String, String>,
}

pub type Catalog = BTreeMap<i32, Definition>;

pub fn name<'a>(catalog: &'a Catalog, id: i32, language: &str) -> Option<&'a str> {
    let names = &catalog.get(&id)?.names;
    names.get(language).or_else(|| names.get("english")).map(String::as_str)
}

#[derive(Default)]
pub struct Profile {
    unlocked: BTreeSet<i32>,
    dirty: bool,
    write_backup: bool,
}

fn load_slot(path: &Path) -> io::Result<Option<BTreeSet<i32>>> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(serde_json::from_slice(&bytes)?)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

impl Profile {
    pub fn load(path: &Path) -> io::Result<Self> {
        let (primary, backup) = match (load_slot(path), load_slot(&path.with_extension("bak"))) {
            (Ok(primary), Ok(backup)) => (primary, backup),
            (Ok(Some(primary)), Err(_)) => (Some(primary), None),
            (Err(_), Ok(Some(backup))) => (None, Some(backup)),
            (Err(error), _) | (_, Err(error)) => return Err(error),
        };
        let write_backup = primary.as_ref().is_some_and(|ids| ids.len() >= backup.as_ref().map_or(0, BTreeSet::len));
        let unlocked = primary.into_iter().chain(backup).flatten().collect();
        Ok(Self { unlocked, dirty: false, write_backup })
    }

    pub fn unlocked(&self) -> impl Iterator<Item = i32> + '_ {
        self.unlocked.iter().copied()
    }

    pub fn merge(&mut self, earned: &BTreeSet<i32>) -> Vec<i32> {
        let new: Vec<i32> = earned.iter().copied()
            .filter(|id| (1..=75).contains(id) && self.unlocked.insert(*id))
            .collect();
        self.dirty |= !new.is_empty();
        new
    }

    pub fn save(&mut self, path: &Path) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let backup = path.with_extension("bak");
        let target = if self.write_backup { &backup } else { path };
        let temp = path.with_extension("tmp");
        fs::write(&temp, serde_json::to_vec(&self.unlocked)?)?;
        // Vita's rename can reject an existing destination. Only replace the older
        // slot, so interruption still leaves the previous complete profile readable.
        match fs::remove_file(target) {
            Ok(()) => {},
            Err(error) if error.kind() == io::ErrorKind::NotFound => {},
            Err(error) => return Err(error),
        }
        fs::rename(temp, target)?;
        self.write_backup = !self.write_backup;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
#[test]
fn awards_survive_reloading_older_characters_without_duplicates() {
    let dir = std::env::temp_dir().join(format!("newvitas-awards-test-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let path = dir.join("achievements.json");
    let mut profile = Profile::load(&path).unwrap();
    assert_eq!(profile.merge(&BTreeSet::from([0, 31, 75, 76])), [31, 75]);
    profile.save(&path).unwrap();
    let mut profile = Profile::load(&path).unwrap();
    assert_eq!(profile.merge(&BTreeSet::from([31, 1])), [1]);
    profile.save(&path).unwrap();
    assert_eq!(fs::read_to_string(path.with_extension("bak")).unwrap(), "[1,31,75]");
    // A crash after removing the old slot, before moving the temporary file.
    fs::remove_file(&path).unwrap();
    fs::write(path.with_extension("tmp"), "[1,").unwrap();
    let mut profile = Profile::load(&path).unwrap();
    assert_eq!(profile.merge(&BTreeSet::from([1, 2, 31, 75])), [2]);
    profile.save(&path).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), "[1,2,31,75]");
    fs::remove_dir_all(dir).unwrap();
}
