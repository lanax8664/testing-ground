//! The Pip-Boy's STATS General page from NVForever's game [NVForever docs/spec-notes/
//! pipboy.md, General]: the reputations with fame or infamy (their titles by the levels of
//! each), the 43 statistics with their counters, and the karma (alignment, picture, title,
//! number).

use crate::gamelayer::GameLayer;
use fnv_game::functions as gf;
use fnv_sim::FormId;
use nvv_game::pipboy::{GeneralPage, Karma, Reputation};

/// The titles of the fame and infamy levels (0–3 each), by fame then infamy: NVForever's
/// own words (engine/nvf-play/src/reputation.rs `TITLES`, #2982).
const TITLES: [[&str; 4]; 4] = [
    ["Neutral", "Distrusted", "Despised", "Reviled"],
    ["Welcomed", "Uncertain", "Rough Helper", "Kind Brute"],
    ["Trusted", "Lovable Rogue", "Puzzle", "Feared Benefactor"],
    ["Celebrated", "Cheerful Scoundrel", "Grim Champion", "Enigma"],
];

/// The karma's picture by its alignment [NVForever `karma_titles::karma_alignment`].
fn karma_picture(word: &str) -> &'static str {
    match word {
        "Very Good" => "karma_saintly",
        "Good" => "karma_good",
        "Very Evil" => "karma_evil",
        "Evil" => "karma_bad",
        _ => "karma_neutral",
    }
}

impl GameLayer {
    /// The General page's figures; the statistics' names with "--" without the game.
    pub fn general_page(&mut self) -> GeneralPage {
        let names = fnv_game::misc_stats::NAMES;
        let GameLayer::Running(g, ..) = self else {
            return GeneralPage { stats: names.iter().map(|n| (n.to_string(), "--".to_string())).collect(), ..GeneralPage::default() };
        };
        let stats = names.iter().enumerate().map(|(code, n)| (n.to_string(), format!("{}", g.misc_stat(code as u16).round() as i64))).collect();
        let karma = g.player_karma().map(|(word, title)| {
            let value = gf::actor_value(g, FormId::PLAYER_REF, fnv_game::actor_values::KARMA).unwrap_or(0.0);
            Karma { word: word.to_string(), picture: karma_picture(word).to_string(), title, value: value.round() as i32 }
        });
        // The reputations with any fame or infamy, by name; the real ones (a disguise's
        // hidden part counted back in).
        let mut reputations: Vec<Reputation> = Vec::new();
        let g: &fnv_game::Game = g;
        for &rep in g.player.reputation.keys() {
            let [infamy, fame] = gf::reputation_real(g, rep);
            if fame <= 0.0 && infamy <= 0.0 {
                continue;
            }
            let scale = g.data.reputations.get(&rep).copied().unwrap_or(0.0) as f64;
            let (f, i) = (gf::reputation_level(fame, scale).min(3), gf::reputation_level(infamy, scale).min(3));
            let name = g.data.reputation_names.get(&rep).cloned().unwrap_or_else(|| g.data.name(rep));
            reputations.push(Reputation { name, title: TITLES[f][i].to_string(), fame: fame.round() as i32, infamy: infamy.round() as i32 });
        }
        reputations.sort_by(|a, b| a.name.cmp(&b.name));
        GeneralPage { stats, karma, reputations }
    }
}
