//! `nvv-actors --idles`: the clips of the idle tree (IDLE records), cooked against the
//! skeleton of the folder they lie in, for what the game asks actors to play: a script's
//! `PlayIdle`, a package's idles, a dialogue response's speaker idle (Doc Mitchell's
//! `VCG01DocWhoaThere`, `VCG01DocGiveMirror`) and the talking gestures the idle tree gives
//! (NVForever docs/spec-notes/idles.md §1, §12).
//!
//! Written: `actors/idles.txt`, one line per clip and one per skeleton folder:
//!
//! - `idle <kf path> <cooked clip> <length> <loop start|-> <loop end|-> <fade in> <fade out> <skeleton>`:
//!   the `.kf` as the IDLE names it (`meshes\…`, lower case), its cooked clip, its length
//!   in seconds, the stretch that loops (`StartLoop` / `EndLoop` keys) and its fades
//!   (`Blend:`, `BlendIn:`, `BlendOut:` keys, frames at 30 a second; 0.2 s without), read
//!   by NVForever's `fnv_actor::idle_play::IdleKeys` [hypotheses there, idles.md §3];
//! - `skel <skeleton> <folder>`: the folder below `meshes\` whose idle tree an actor of
//!   that cooked skeleton walks (`characters\_male`, `creatures\nvsecuritron`).
//!
//! The skeleton of a clip is `<folder>\skeleton.nif`, the folder being the part of its
//! path before `\idleanims\`, `\specialanims\` or `\locomotion\` [observed: the IDLE
//! records' files lie in such folders under the skeleton's; animation.md §3.1].

use crate::Out;
use fnv_actor::idle::{ModelKind, Idles};
use fnv_actor::idle_play::IdleKeys;
use fnv_esm::{LoadOrder, Schema};
use std::collections::{BTreeMap, BTreeSet};

const SUBFOLDERS: [&str; 3] = ["\\idleanims\\", "\\specialanims\\", "\\locomotion\\"];

/// The skeleton folder of a clip path (`meshes\characters\_male`), if it lies in one.
fn folder_of(kf: &str) -> Option<&str> {
    SUBFOLDERS.iter().filter_map(|s| kf.find(s)).min().map(|i| &kf[..i])
}

pub fn cook(lo: &LoadOrder, schema: &Schema, out: &mut Out) -> String {
    let idles = Idles::build(lo, schema);
    let paths: BTreeSet<String> = idles.idles.values().filter(|i| i.model_kind() == ModelKind::Kf).filter_map(|i| i.model_path()).collect();
    let mut lines = Vec::new();
    let mut skels: BTreeMap<String, String> = BTreeMap::new();
    let (mut cooked, mut no_skeleton, mut no_clip) = (0usize, 0usize, 0usize);
    for kf in &paths {
        let Some(folder) = folder_of(kf) else {
            no_skeleton += 1;
            continue;
        };
        let Some((skel_name, sk)) = out.skeleton(&format!("{folder}\\skeleton.nif")) else {
            no_skeleton += 1;
            continue;
        };
        let Some(clip) = out.clip(folder, &format!("idle:{kf}"), std::slice::from_ref(kf), &sk) else {
            no_clip += 1;
            continue;
        };
        let (len, keys) = out.clip_keys.get(&clip).cloned().unwrap_or((0.0, Vec::new()));
        let k = IdleKeys::read(0.0, len, &keys);
        let (a, b) = k.loop_range.map_or(("-".to_string(), "-".to_string()), |(a, b)| (format!("{a:.3}"), format!("{b:.3}")));
        lines.push(format!("idle {kf} {clip} {len:.3} {a} {b} {:.3} {:.3} {skel_name}", k.blend_in, k.blend_out));
        skels.insert(skel_name, folder.trim_start_matches("meshes\\").to_string());
        cooked += 1;
    }
    let mut text = String::new();
    for (s, f) in &skels {
        text.push_str(&format!("skel {s} {f}\n"));
    }
    for l in lines {
        text.push_str(&l);
        text.push('\n');
    }
    std::fs::create_dir_all(out.dir.join(nvv_cooked::actors::ACTOR_DIR)).expect("actors folder");
    std::fs::write(out.dir.join(nvv_cooked::actors::ACTOR_DIR).join("idles.txt"), &text).expect("idles.txt");
    format!("idles: {} IDLE records, {} clip files named: {cooked} cooked, {no_skeleton} without a skeleton beside them, {no_clip} not read; {} skeleton folders", idles.idles.len(), paths.len(), skels.len())
}

#[cfg(test)]
mod tests {
    use super::folder_of;

    #[test]
    fn folders() {
        assert_eq!(folder_of("meshes\\characters\\_male\\idleanims\\talk.kf"), Some("meshes\\characters\\_male"));
        assert_eq!(folder_of("meshes\\creatures\\nvsecuritron\\specialanims\\x.kf"), Some("meshes\\creatures\\nvsecuritron"));
        assert_eq!(folder_of("meshes\\loose.kf"), None);
    }
}
