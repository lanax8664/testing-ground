//! Bind grounded creature attacks to the skeletons used by the cooked actors.

use crate::{short_hash, Out};
use std::collections::{BTreeMap, BTreeSet};

pub fn cook(out: &mut Out) -> std::io::Result<(usize, usize)> {
    let actors = out.dir.join(nvv_cooked::actors::ACTOR_DIR);
    let roster = std::fs::read_to_string(actors.join("actors.txt"))?;
    let skeletons: BTreeSet<_> = roster.lines().filter_map(|line| line.split_whitespace().nth(9)).collect();
    let assets = out.vfs.list("meshes\\");
    let mut by_folder = BTreeMap::new();
    for path in &assets {
        let Some((folder, name)) = path.rsplit_once('\\') else { continue };
        if !name.ends_with(".nif") || !name.starts_with("skeleton") || folder.contains("\\characters\\") {
            continue;
        }
        let id = format!("{}.nvb", short_hash(path));
        if skeletons.contains(id.as_str()) {
            by_folder.entry(folder).or_insert_with(Vec::new).push((id, path));
        }
    }
    let mut catalog = String::new();
    let (mut rigs, mut clips) = (0, 0);
    for (folder, skeleton_paths) in by_folder {
        let prefix = format!("{folder}\\");
        let mut candidates = BTreeMap::new();
        for path in &assets {
            let Some(rest) = path.strip_prefix(&prefix) else { continue };
            let name = rest.strip_prefix("specialanims\\").unwrap_or(rest);
            let Some(stem) = name.strip_suffix(".kf").filter(|n| !n.contains('\\')) else { continue };
            let Some(group) = stem.strip_prefix("h2hattack").or_else(|| stem.strip_prefix("attack")) else { continue };
            // Forward power clips need root motion. Standing power attacks can use the
            // same grounded movement and blocking as an ordinary bite or swipe.
            let power = group == "power";
            if !power && (group.contains("power") || ["up", "down", "is"].iter().any(|suffix| group.ends_with(suffix))) {
                continue;
            }
            candidates.entry(name).or_insert((path, power));
        }
        for (id, path) in skeleton_paths {
            let Some(bytes) = out.vfs.read(path) else { continue };
            let Ok(skeleton) = crate::skeleton(&bytes, &out.schema) else { continue };
            let before = clips;
            for (name, (path, power)) in &candidates {
                let Some(clip) = out.clip(folder, &format!("creature:{id}:{name}"), std::slice::from_ref(*path), &skeleton) else { continue };
                let (len, keys) = &out.clip_keys[&clip];
                let hit = keys.iter().find_map(|(t, key)| {
                    key.lines().any(|line| line.trim().eq_ignore_ascii_case("hit")).then_some(*t)
                });
                let Some(hit) = hit.filter(|t| *t > 0.0 && *t <= *len) else { continue };
                let kind = if *power { "power" } else { "strike" };
                catalog.push_str(&format!("{id} {clip} {len:.4} {hit:.4} {kind} {name}\n"));
                clips += 1;
            }
            rigs += usize::from(clips != before);
        }
    }
    std::fs::write(actors.join("creature_attacks.txt"), catalog)?;
    Ok((rigs, clips))
}
