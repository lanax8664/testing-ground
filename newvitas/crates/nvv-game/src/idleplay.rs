//! Playing one idle animation (NVForever `fnv_actor::idle_play`, docs/spec-notes/idles.md
//! §3) on the cooked idle clips (`actors/idles.txt`, `nvv-actors --idles`): the clips'
//! index, and one idle's loops and fades. Which idle an actor plays and why is NVForever's
//! game (`newvitas` src/gameidles.rs drives it).

use std::collections::HashMap;
use std::path::Path;

/// One cooked idle clip (`actors/idles.txt`).
#[derive(Clone, Debug)]
pub struct IdleClip {
    pub clip: String,
    pub len: f32,
    pub loop_range: Option<(f32, f32)>,
    pub fade_in: f32,
    pub fade_out: f32,
    pub skeleton: String,
}

/// The cooked idle clips by the `.kf` the IDLE names, and each skeleton's folder (whose
/// part of the idle tree its actors walk).
#[derive(Default)]
pub struct IdleClips {
    pub by_path: HashMap<String, IdleClip>,
    folder_by_skeleton: HashMap<String, String>,
}

impl IdleClips {
    pub fn load(cooked: &Path) -> IdleClips {
        let mut c = IdleClips::default();
        let Ok(text) = std::fs::read_to_string(cooked.join(nvv_cooked::actors::ACTOR_DIR).join("idles.txt")) else { return c };
        for line in text.lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            match f.as_slice() {
                ["skel", skel, folder] => {
                    c.folder_by_skeleton.insert(skel.to_string(), folder.to_string());
                }
                ["idle", path, clip, len, a, b, fin, fout, skel] => {
                    let num = |s: &str| s.parse::<f32>().ok();
                    let loop_range = match (num(a), num(b)) {
                        (Some(a), Some(b)) if b > a => Some((a, b)),
                        _ => None,
                    };
                    c.by_path.insert(
                        path.to_string(),
                        IdleClip { clip: clip.to_string(), len: num(len).unwrap_or(0.0), loop_range, fade_in: num(fin).unwrap_or(0.2), fade_out: num(fout).unwrap_or(0.2), skeleton: skel.to_string() },
                    );
                }
                _ => {}
            }
        }
        c
    }

    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    pub fn folder(&self, skeleton: &str) -> Option<&str> {
        self.folder_by_skeleton.get(skeleton).map(String::as_str)
    }
}

/// An IDLE's model as the cooked index has it: `meshes\…`, lower case, backslashes.
pub fn normalize(model: &str) -> String {
    let n = model.trim().replace('/', "\\").to_ascii_lowercase();
    if n.starts_with("meshes\\") {
        n
    } else {
        format!("meshes\\{n}")
    }
}

/// One idle playing on one actor.
pub struct Run {
    /// The IDLE's FormID.
    pub idle: u32,
    pub clip: IdleClip,
    /// Seconds into the clip, and since the idle started.
    pub t: f32,
    pub age: f32,
    /// Passes of its loop still to play (this one included); `None` until it is left.
    pub passes: Option<u32>,
    /// Seconds since it ended and began to fade out.
    pub out: Option<f32>,
}

impl Run {
    pub fn new(idle: u32, clip: IdleClip, passes: Option<u32>) -> Run {
        Run { idle, clip, t: 0.0, age: 0.0, passes, out: None }
    }

    /// Advance by `dt`; true in the step it ends (its clip's end on its last pass).
    pub fn advance(&mut self, dt: f32) -> bool {
        self.age += dt;
        if let Some(o) = self.out.as_mut() {
            *o += dt;
            return false;
        }
        self.t += dt;
        let (from, to) = self.clip.loop_range.unwrap_or((0.0, self.clip.len));
        let span = to - from;
        if span > 1e-3 && self.passes != Some(1) && self.t >= to {
            let over = ((self.t - to) / span).floor() + 1.0;
            match self.passes {
                Some(n) if over >= (n - 1) as f32 => {
                    self.t -= (n - 1) as f32 * span;
                    self.passes = Some(1);
                }
                Some(n) => {
                    self.t -= over * span;
                    self.passes = Some(n - over as u32);
                }
                None => self.t -= over * span,
            }
        }
        if self.passes == Some(1) && self.t >= self.clip.len {
            self.t = self.clip.len;
            self.out = Some(0.0);
            return true;
        }
        false
    }

    pub fn weight(&self) -> f32 {
        let fin = if self.clip.fade_in > 1e-3 { (self.age / self.clip.fade_in).min(1.0) } else { 1.0 };
        let fout = match self.out {
            Some(o) if self.clip.fade_out > 1e-3 => (1.0 - o / self.clip.fade_out).max(0.0),
            Some(_) => 0.0,
            None => 1.0,
        };
        fin * fout
    }

    pub fn ended(&self) -> bool {
        self.out.is_some()
    }

    pub fn done(&self) -> bool {
        self.out.is_some_and(|o| o >= self.clip.fade_out)
    }

    /// Fades out now, from where it is.
    pub fn stop(&mut self) {
        if self.out.is_none() {
            self.out = Some(0.0);
            self.passes = Some(1);
        }
    }

    /// Asked again while it shows: one under way plays on; one that ended shows again
    /// from its fade-out [NVForever `IdlePlay::again`, idles.md §3].
    pub fn again(&mut self) {
        self.out = None;
        self.age = self.age.max(self.clip.fade_in);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clip(len: f32, loop_range: Option<(f32, f32)>) -> IdleClip {
        IdleClip { clip: "c".into(), len, loop_range, fade_in: 0.2, fade_out: 0.2, skeleton: "s".into() }
    }

    fn run(len: f32, loop_range: Option<(f32, f32)>, passes: Option<u32>) -> Run {
        Run::new(1, clip(len, loop_range), passes)
    }

    #[test]
    fn once_ends_and_fades() {
        let mut r = run(1.0, None, Some(1));
        assert!(!r.advance(0.5));
        assert!(r.advance(0.6));
        assert_eq!(r.t, 1.0);
        assert!(!r.done());
        r.advance(0.25);
        assert!(r.done());
    }

    #[test]
    fn loops_between_keys() {
        let mut r = run(3.0, Some((1.0, 2.0)), Some(3));
        r.advance(2.5); // past the loop's end: back to 1.5, two passes left
        assert!((r.t - 1.5).abs() < 1e-4);
        assert_eq!(r.passes, Some(2));
        r.advance(1.0); // the last pass
        assert_eq!(r.passes, Some(1));
        assert!(r.advance(1.6));
    }

    #[test]
    fn forever_until_stopped() {
        let mut r = run(2.0, None, None);
        for _ in 0..100 {
            assert!(!r.advance(0.3));
        }
        r.stop();
        r.advance(0.3);
        assert!(r.done());
    }

    #[test]
    fn weight_fades_in_and_out() {
        let mut r = run(2.0, None, Some(1));
        assert_eq!(r.weight(), 0.0);
        r.advance(0.1);
        assert!((r.weight() - 0.5).abs() < 1e-4);
        r.advance(1.95);
        r.advance(0.1);
        assert!((r.weight() - 0.5).abs() < 1e-3);
    }

    #[test]
    fn paths() {
        assert_eq!(normalize("Characters\\_Male\\IdleAnims\\Talk.kf"), "meshes\\characters\\_male\\idleanims\\talk.kf");
        assert_eq!(normalize("meshes/x.kf"), "meshes\\x.kf");
    }
}
