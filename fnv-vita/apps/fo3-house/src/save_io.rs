//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

pub(crate) fn copy_inventory(dst: &mut Inventory, src: &Inventory) {
    dst.slots = src.slots;
    dst.slot_count = src.slot_count;
    dst.picked_refs = src.picked_refs;
    dst.picked_count = src.picked_count;
}

pub(crate) fn safe_saved_cell_name(name: &str) -> bool {
    !name.is_empty()
        && name.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
        })
}
pub(crate) fn quicksave_file_path(quest_dir: &Path) -> std::path::PathBuf {
    quest_dir.join("save").join("quick.sav")
}
pub(crate) fn legacy_quicksave_file_path(quest_dir: &Path) -> std::path::PathBuf {
    quest_dir.join("saves").join("quick.sav")
}
pub(crate) fn current_cell_form_id(cells: &[game::world::WorldCellEntry], cell_name: &str) -> Option<u32> {
    cells.iter()
        .find(|cell| cell.is_interior() && !cell.editor_id().is_empty() && cell.editor_id().eq_ignore_ascii_case(cell_name))
        .map(|cell| cell.form_id())
}
/// Replace the save atomically: a crash while writing `.tmp` leaves the
/// previous `quick.sav` untouched. The temporary file is a sibling so rename
/// stays on the same filesystem.
pub(crate) fn atomic_replace_save(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut temporary_name = path.as_os_str().to_os_string();
    temporary_name.push(".tmp");
    let temporary_path = std::path::PathBuf::from(temporary_name);
    let write_result = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temporary_path)?;
        file.write_all(bytes)?;
        file.sync_all()
    })();
    if let Err(error) = write_result {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }

    if let Err(error) = fs::rename(&temporary_path, path) {
        let _ = fs::remove_file(&temporary_path);
        return Err(error);
    }
    Ok(())
}

#[cfg(test)]
mod quicksave_file_tests {
    use super::{atomic_replace_save, current_cell_form_id, quicksave_file_path};
    use game::world::WorldCellEntry;
    use std::fs;
    use std::path::Path;

    #[test]
    fn quicksave_uses_the_requested_single_save_directory() {
        assert_eq!(
            quicksave_file_path(Path::new("ux0:data/fo3house")).as_path(),
            Path::new("ux0:data/fo3house/save/quick.sav"),
        );
    }

    #[test]
    fn atomic_replace_publishes_the_complete_hand_built_payload() {
        let root = std::env::temp_dir().join(format!("fnv-vita-quicksave-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let path = root.join("quick.sav");
        fs::write(&path, b"SAV1-old").unwrap();
        let payload = b"SAV1\x05\x00\x00\x00hand-built-test-payload";
        atomic_replace_save(&path, payload).unwrap();
        assert_eq!(fs::read(&path).unwrap(), payload);
        assert!(!root.join("quick.sav.tmp").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn current_cell_lookup_matches_editor_ids_without_guessing_exterior_pack_names() {
        let cells = [
            WorldCellEntry::new(0x0000_0123, 0x0000_0100, true, false, "GoodspringsSchoolhouse").unwrap(),
            WorldCellEntry::new(0x0000_0124, 0x0000_0100, false, false, "WastelandNV").unwrap(),
        ];
        assert_eq!(current_cell_form_id(&cells, "GoodspringsSchoolhouse"), Some(0x0000_0123));
        assert_eq!(current_cell_form_id(&cells, "goodspringsschoolhouse"), Some(0x0000_0123));
        assert_eq!(current_cell_form_id(&cells, "WastelandNV"), None);
        assert_eq!(current_cell_form_id(&cells, "WastelandNV_-18_0"), None);
    }
}

pub(crate) fn write_quick_save(
    state: &mut game::host::GameState<'_, '_>,
    inventory: &Inventory,
    extra: &mut game::save::SaveExtra,
    cell_name: &str,
    position: game::host::Vec3,
    rotation: game::host::Vec3,
    play_time_seconds: u64,
    path: &Path,
) -> Result<usize, String> {
    let player_inventory = state
        .player_inventory_mut()
        .ok_or_else(|| "player reference inventory is unavailable".to_owned())?;
    copy_inventory(player_inventory, inventory);
    let previous_cell_id = state.player_cell_id;
    let cell_id = match current_cell_form_id(state.world.refs.cells(), cell_name) {
        Some(cell_id) => cell_id,
        None => {
            log_line(&format!("quicksave: no CELL EditorID match for {cell_name}; retaining player cell FormID {previous_cell_id:#010x}"));
            previous_cell_id
        }
    };
    state.set_player_location(cell_id, position);
    extra.player_position = position;
    extra.player_rotation = rotation;
    extra.current_cell_name.clear();
    extra.current_cell_name.push_str(cell_name);
    extra.play_time_seconds = play_time_seconds;

    let bytes = game::save::save(state, extra);
    let size = bytes.len();
    atomic_replace_save(path, &bytes).map_err(|error| error.to_string())?;
    Ok(size)
}

// Inventory's save-backed picked-ref array is deliberately embedded in every
// reference inventory and is capped at 256 entries. Keep a session-wide mirror
// so a full save ledger cannot make a successfully picked world reference respawn
// when its cell's physics/sidecar data is loaded again.
pub(crate) type SessionPickedRefs = std::collections::HashSet<u32>;

pub(crate) fn seed_session_picked_refs(inventory: &Inventory) -> SessionPickedRefs {
    inventory.picked_refs[..inventory.picked_count]
        .iter()
        .copied()
        .collect()
}

/// Record a pick in the session ledger even when the compact save-backed list is full.
/// The return value reports whether the pick also fit in Inventory's save-backed list.
pub(crate) fn remember_picked_item(
    inventory: &mut Inventory,
    session_picked_refs: &mut SessionPickedRefs,
    form_id: u32,
) -> bool {
    if form_id == 0 {
        return false;
    }
    session_picked_refs.insert(form_id);
    inventory.mark_ref_picked_up(form_id)
}

pub(crate) fn apply_session_picked_items(items: &mut [PlacedItem], session_picked_refs: &SessionPickedRefs) {
    for item in items {
        if session_picked_refs.contains(&item.form_id) {
            item.picked = true;
        }
    }
}

pub(crate) fn should_remove_picked_reference(
    form_id: u32,
    world_disabled: bool,
    session_picked_refs: &SessionPickedRefs,
) -> bool {
    world_disabled || session_picked_refs.contains(&form_id)
}

#[cfg(test)]
mod picked_item_reload_tests {
    use super::{
        apply_session_picked_items, remember_picked_item, seed_session_picked_refs,
        should_remove_picked_reference, PlacedItem,
    };
    use game::inventory::{Inventory, MAX_PICKED_REFS};

    fn item(form_id: u32) -> PlacedItem {
        PlacedItem {
            form_id,
            base_fid: 0x0000_1234,
            kind_code: 1,
            pos: [0.0, 0.0, 0.0],
            value: 1,
            weight: 0.1,
            name: "Stimpak".to_owned(),
            picked: false,
        }
    }

    #[test]
    fn picked_item_stays_gone_after_same_cell_reload_when_save_ledger_is_full() {
        let mut inventory = Inventory::new();
        for form_id in 1..=MAX_PICKED_REFS as u32 {
            assert!(inventory.mark_ref_picked_up(form_id));
        }
        let mut session_picked_refs = seed_session_picked_refs(&inventory);
        let picked_form_id = 0x0017_4A8B;
        assert!(!remember_picked_item(
            &mut inventory,
            &mut session_picked_refs,
            picked_form_id,
        ));

        // Recreate the same cell's .items rows exactly as a cell reload does.
        let mut reloaded_items = [item(picked_form_id), item(picked_form_id + 1)];
        apply_session_picked_items(&mut reloaded_items, &session_picked_refs);

        assert!(reloaded_items[0].picked);
        assert!(!reloaded_items[1].picked);
        assert!(should_remove_picked_reference(
            picked_form_id,
            false,
            &session_picked_refs,
        ));
        assert!(!should_remove_picked_reference(
            picked_form_id + 1,
            false,
            &session_picked_refs,
        ));
    }
}

