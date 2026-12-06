// @GP02 runtime game profile
//! fo3 branch: which game the cooked data is for (Fallout: New Vegas or Fallout 3), and the
//! values New Vitas hard-coded for New Vegas. Shared by the app and the cook tools (`nvv-cook`
//! re-exports it as @GP01). The cook writes the game into `game.txt` (`fnv` / `fo3`) in the
//! cooked folder; the app reads it at boot ([`load`]) and sets the process-wide current game.
//! Values are the games' own form IDs / editor IDs [observed in the masters].

use std::sync::atomic::{AtomicU8, Ordering};

/// File in the cooked folder naming the game: one line, `fnv` or `fo3`.
pub const FILE: &str = "game.txt";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Game {
    Fnv,
    Fo3,
}

static CURRENT: AtomicU8 = AtomicU8::new(0);

/// Sets the process-wide current game (default New Vegas).
pub fn set(game: Game) {
    CURRENT.store(game as u8, Ordering::Relaxed);
}

/// The process-wide current game.
pub fn current() -> Game {
    if CURRENT.load(Ordering::Relaxed) == Game::Fo3 as u8 { Game::Fo3 } else { Game::Fnv }
}

/// The game a cooked folder is for (`game.txt`; New Vegas when it is missing or unknown).
pub fn read(dir: &std::path::Path) -> Game {
    std::fs::read_to_string(dir.join(FILE)).ok().and_then(|t| Game::parse(&t)).unwrap_or(Game::Fnv)
}

/// Reads a cooked folder's game and makes it the current one.
pub fn load(dir: &std::path::Path) -> Game {
    let g = read(dir);
    set(g);
    g
}

/// Writes a cooked folder's `game.txt`.
pub fn write(dir: &std::path::Path, game: Game) -> std::io::Result<()> {
    std::fs::write(dir.join(FILE), format!("{}\n", game.tag()))
}

impl Game {
    /// The game whose master leads `plugins` (New Vegas when neither is there).
    pub fn from_plugins<S: AsRef<str>>(plugins: &[S]) -> Game {
        if plugins.iter().any(|p| p.as_ref().eq_ignore_ascii_case("Fallout3.esm")) { Game::Fo3 } else { Game::Fnv }
    }

    /// `fnv` / `fo3` (the text of `game.txt`).
    pub fn tag(self) -> &'static str {
        match self {
            Game::Fnv => "fnv",
            Game::Fo3 => "fo3",
        }
    }

    pub fn parse(text: &str) -> Option<Game> {
        match text.trim().to_ascii_lowercase().as_str() {
            "fnv" => Some(Game::Fnv),
            "fo3" => Some(Game::Fo3),
            _ => None,
        }
    }

    /// The main exterior worldspace: WastelandNV (000DA726) / Wasteland (0000003C).
    pub fn main_world(self) -> u32 {
        match self {
            Game::Fnv => 0x000D_A726,
            Game::Fo3 => 0x0000_003C,
        }
    }

    /// The main worldspace's folder name under meshes\landscape\lod and textures\landscapelod.
    pub fn main_world_lod_name(self) -> &'static str {
        match self {
            Game::Fnv => "wastelandnv",
            Game::Fo3 => "wasteland",
        }
    }

    /// The exterior cell (of [`Game::main_world`]) a new game's first cells load around:
    /// Goodsprings (-18, 0) / Vault101Exterior (000010C1, grid -4, -4: the cell outside Vault
    /// 101's door) [observed: Fallout3.esm CELL XCLC].
    pub fn start_cell(self) -> (i32, i32) {
        match self {
            Game::Fnv => (-18, 0),
            Game::Fo3 => (-4, -4),
        }
    }

    /// The name a save and the Pip-Boy show before the player is named: New Vegas "Courier";
    /// Fallout 3 "Vault Dweller" [CHOICE: the data names none].
    pub fn default_player_name(self) -> &'static str {
        match self {
            Game::Fnv => "Courier",
            Game::Fo3 => "Vault Dweller",
        }
    }

    /// The main worldspace's FULL name [observed: WastelandNV "Mojave Wasteland", Wasteland 0000003C "Capital Wasteland"].
    pub fn main_world_name(self) -> &'static str {
        match self {
            Game::Fnv => "Mojave Wasteland",
            Game::Fo3 => "Capital Wasteland",
        }
    }

    /// The loading screen's first / second line [CHOICE wording; the place from the worldspace name].
    pub fn loading_text(self, people: bool) -> &'static str {
        match (self, people) {
            (Game::Fnv, false) => "Loading the Mojave...",
            (Game::Fnv, true) => "Loading the people of the Mojave...",
            (Game::Fo3, false) => "Loading the Capital Wasteland...",
            (Game::Fo3, true) => "Loading the people of the Capital Wasteland...",
        }
    }

    /// The mod-profile menu label of the plain game.
    pub fn plain_label(self) -> &'static str {
        match self {
            Game::Fnv => "Fallout: New Vegas (no mods)",
            Game::Fo3 => "Fallout 3 (no mods)",
        }
    }

    /// The start cell's name (the fly-mode place list when no map markers are cooked).
    pub fn start_place_name(self) -> &'static str {
        match self {
            Game::Fnv => "Goodsprings",
            Game::Fo3 => "Vault 101",
        }
    }

    /// The script lines a new game runs (as the player) to put the player where the game
    /// starts, before [`Game::chargen_quest`] starts.
    ///
    /// New Vegas: the start marker in Doc Mitchell's house (VCG00 stage 0 moves the player
    /// there [observed by NVForever, runner.rs NEW_GAME_START]).
    ///
    /// Fallout 3: none; CG00 ([`Game::chargen_quest`]) stage 0 moves the player to
    /// `CG00PlayerStartMarker` (00039562, cell Vault101d 00028138) itself [observed:
    /// Fallout3.esm, CG00 stage 0 `player.moveto 00039562`].
    pub fn new_game_script(self) -> &'static [&'static str] {
        match self {
            Game::Fnv => &["player.moveto VCG01PlayerStartMarkerREF"],
            Game::Fo3 => &[],
        }
    }

    /// The debug start (`DEBUG_START_FILE` on the card; no chargen quest): New Vegas
    /// none (its own start).
    ///
    /// Fallout 3: the Vault 101 exit:
    /// - The player lands where the vault cave's door out puts them: `Vault101CaveDoorInterior`
    ///   (00024720, cell Vault101a) has XTEL door 00018612 `Vault101CaveDoorExterior`,
    ///   arrival (-14940.13, -13917.43, 14344.79), heading 1.403; that door stands at
    ///   (-15047.11, -13942.58, 14349.41) in Vault101Exterior (-4, -4) [observed:
    ///   Fallout3.esm, fnvtool esm decode]. MoveTo the door plus the difference = the arrival
    ///   (the heading comes out the door's 1.342, 3.5 degrees off; CHOICE).
    /// - The Pip-Boy and its glove, as the game's own lines give them back after the
    ///   simulation (MQ04 script: `Player.Additem Pipboy 1 1`, `Player.EquipItem Pipboy 1 1`,
    ///   `player.AddItem PipboyGlove 1 1`, `Player.EquipItem PipboyGlove 1 1`) [observed].
    /// - The vault's gifts the escape gives (CG04 stage 5, Amata: `player.additem weap10mmPistol 1`,
    ///   `player.additem ammo10mm 36`; CG04: `player.additem vaultsuit101 1 1`) [observed:
    ///   Fallout3.esm SCTX], equipped (the pistol in hand, the suit worn: CHOICE, what a
    ///   player leaving the vault has on); the BB gun and the rest are left out (CHOICE).
    /// - `SetStage CG04 200`: what the game does when the player leaves Vault 101 (CG04's quest
    ///   script: `if getStage CG04 >= 10 && getStage MQ01 < 10` and the player not in Vault101,
    ///   `setstage CG04 200`); its result script completes CG04, gives 200 XP, starts MS16,
    ///   `SetInCharGen 0`, `addachievement 3`, `stopQuest CG04`, `setstage MQ01 10` [observed].
    pub fn debug_start_script(self) -> &'static [&'static str] {
        match self {
            Game::Fnv => &[],
            Game::Fo3 => &[
                "player.moveto Vault101CaveDoorExterior 106.98 25.16 -4.62",
                "player.additem Pipboy 1 1",
                "player.equipitem Pipboy 1 1",
                "player.additem PipboyGlove 1 1",
                "player.equipitem PipboyGlove 1 1",
                "player.additem VaultSuit101 1 1",
                "player.equipitem VaultSuit101 1 1",
                "player.additem Weap10mmPistol 1 1",
                "player.additem Ammo10mm 36 1",
                "player.equipitem Weap10mmPistol 1 1",
                "SetStage CG04 200",
            ],
        }
    }

    /// The weapon a new game's player holds (the one [`Game::debug_start_script`] equips):
    /// Fallout 3 `Weap10mmPistol` (0000434F) [observed: Fallout3.esm]; New Vegas none (the
    /// first cooked weapon, the 9mm pistol).
    pub fn start_weapon(self) -> Option<u32> {
        match self {
            Game::Fnv => None,
            Game::Fo3 => Some(0x0000_434F),
        }
    }

    /// The character-generation quest a new game starts as the New Game menu does: VCG00
    /// (New Vegas); CG00 (Fallout 3, Fallout.ini `SCharGenQuest=0001F388`: the birth; its
    /// MenuMode block sets stage 0 [observed: CG00SCRIPT 0003A17C]).
    pub fn chargen_quest(self) -> Option<&'static str> {
        match self {
            Game::Fnv => Some("VCG00"),
            Game::Fo3 => Some("CG00"),
        }
    }

    /// The master plugin's file name.
    pub fn master(self) -> &'static str {
        match self {
            Game::Fnv => "FalloutNV.esm",
            Game::Fo3 => "Fallout3.esm",
        }
    }

    /// The plugins the game plays, in their load order: the master, its add-ons, the packs.
    /// Only the master is required.
    pub fn load_order(self) -> &'static [&'static str] {
        match self {
            Game::Fnv => &LOAD_ORDER_FNV,
            Game::Fo3 => &LOAD_ORDER_FO3,
        }
    }
}

const LOAD_ORDER_FNV: [&str; 10] = [
    "FalloutNV.esm",
    "DeadMoney.esm",
    "HonestHearts.esm",
    "OldWorldBlues.esm",
    "LonesomeRoad.esm",
    "GunRunnersArsenal.esm",
    "ClassicPack.esm",
    "MercenaryPack.esm",
    "TribalPack.esm",
    "CaravanPack.esm",
];

/// Fallout 3 (GOTY): the master, then the add-ons in the order the game loads them.
const LOAD_ORDER_FO3: [&str; 6] = ["Fallout3.esm", "Anchorage.esm", "ThePitt.esm", "BrokenSteel.esm", "PointLookout.esm", "Zeta.esm"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_txt_round_trip() {
        let dir = std::env::temp_dir().join(format!("nvv-gp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(read(&dir), Game::Fnv, "missing file = New Vegas");
        write(&dir, Game::Fo3).unwrap();
        assert_eq!(read(&dir), Game::Fo3);
        std::fs::remove_dir_all(&dir).ok();
        assert_eq!(Game::from_plugins(&Game::Fo3.load_order()[..1]), Game::Fo3);
        assert_eq!(Game::Fo3.main_world(), 0x3C);
    }
}
