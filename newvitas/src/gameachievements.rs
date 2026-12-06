use nvv_game::achievements::{self, Catalog, Profile};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub struct UnlockNotice {
    pub id: i32,
    pub text: String,
}

pub struct Achievements {
    catalog: Catalog,
    profile: Profile,
    path: Option<PathBuf>,
    seen: usize,
    retry_after_us: u64,
    language: &'static str,
    notice: &'static str,
}

impl Default for Achievements {
    fn default() -> Self {
        Self { catalog: Catalog::new(), profile: Profile::default(), path: None, seen: 0,
               retry_after_us: 0, language: "english", notice: "Achievement unlocked" }
    }
}

impl Achievements {
    pub fn load() -> Self {
        let catalog_path = Path::new(crate::config::cooked_dir()).join(achievements::CATALOG_FILE);
        let catalog = std::fs::read(&catalog_path)
            .and_then(|bytes| Ok(serde_json::from_slice::<Catalog>(&bytes)?))
            .unwrap_or_else(|error| {
                crate::warn!("Achievement catalog {}: {error}", catalog_path.display());
                Catalog::new()
            });
        let path = Path::new(crate::config::DATA_DIR).join(achievements::CATALOG_FILE);
        let mut awards = match Profile::load(&path) {
            Ok(profile) => {
                for id in profile.unlocked() {
                    crate::trophies::award(id);
                }
                Self { catalog, profile, path: Some(path), ..Self::default() }
            }
            Err(error) => {
                crate::warn!("Achievement profile {}: {error}", path.display());
                Self { catalog, ..Self::default() }
            }
        };
        (awards.language, awards.notice) = match crate::sys::system_language() {
            2 => ("french", "Succès déverrouillé"),
            3 => ("spanish", "Logro desbloqueado"),
            4 => ("german", "Erfolg freigeschaltet"),
            5 => ("italian", "Obiettivo sbloccato"),
            _ => ("english", "Achievement unlocked"),
        };
        awards
    }

    pub fn collect(&mut self, earned: &BTreeSet<i32>, announce: bool, notices: &mut Vec<UnlockNotice>) {
        if earned.len() != self.seen {
            self.seen = earned.len();
            for id in self.profile.merge(earned) {
                crate::trophies::award(id);
                let key = format!("A{id:02}");
                let title = achievements::name(&self.catalog, id, self.language).unwrap_or(&key);
                crate::info!("Achievement {key}: {title}");
                if announce {
                    notices.push(UnlockNotice { id, text: format!("{}: {title}", self.notice) });
                }
            }
        }
        if let Some(path) = &self.path {
            let now = crate::now_us();
            if now >= self.retry_after_us {
                if let Err(error) = self.profile.save(path) {
                    crate::warn!("Achievement profile write: {error}");
                    self.retry_after_us = now + 5_000_000;
                }
            }
        }
    }
}
