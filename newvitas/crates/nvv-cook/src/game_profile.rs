//! @GP01 game profile (cook side)
//! fo3 branch: which game a cook is for, and what New Vitas hard-coded for Fallout: New Vegas.
//! Picked from the load order's master (Fallout3.esm or FalloutNV.esm). Values are the games' own
//! form IDs / editor IDs [observed in the masters].

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Game {
    Fnv,
    Fo3,
}

impl Game {
    /// The game whose master leads `plugins` (New Vegas when neither is there).
    pub fn from_plugins<S: AsRef<str>>(plugins: &[S]) -> Game {
        if plugins.iter().any(|p| p.as_ref().eq_ignore_ascii_case("Fallout3.esm")) { Game::Fo3 } else { Game::Fnv }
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

    /// The master plugin's file name.
    pub fn master(self) -> &'static str {
        match self {
            Game::Fnv => "FalloutNV.esm",
            Game::Fo3 => "Fallout3.esm",
        }
    }
}
