//! The hacking game from the game's own word list (`ui/falloutdict.txt`, cooked by
//! `nvv-loading`): a puzzle for every difficulty, and picking the password grants it.
//! Ignored without the cooked list (`cargo test -p nvv-dialogue --test hacking_words -- --ignored`).

struct Xor(u64);
impl rand_core::RngCore for Xor {
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.0 = x;
        x
    }
    fn fill_bytes(&mut self, d: &mut [u8]) {
        for c in d.chunks_mut(8) {
            let v = self.next_u64().to_le_bytes();
            c.copy_from_slice(&v[..c.len()]);
        }
    }
}

#[test]
#[ignore]
fn puzzles_from_the_game_words() {
    use fnv_game::hacking::{Difficulty, Dictionary, Outcome, Puzzle, Settings};
    let text = std::fs::read_to_string("cooked/ui/falloutdict.txt").expect("cooked word list");
    let dict = Dictionary::parse(&text);
    println!("{} words", dict.len());
    let mut rng = Xor(0x1234_5678_9abc_def1);
    for d in [Difficulty::VeryEasy, Difficulty::Easy, Difficulty::Average, Difficulty::Hard, Difficulty::VeryHard] {
        let n = fnv_game::hacking::word_count(50.0, d, &Settings::default());
        let mut p = Puzzle::new(&dict, d, n, &mut rng).expect("puzzle");
        println!("{:?}: {} words of {} letters; row 0: {}", d, p.words.len(), p.password().len(), p.row_text(0, 0));
        let at = p.words[p.password].start;
        assert_eq!(p.choose(at, &mut rng), Outcome::Granted);
    }
}
