//! ContainerMenu runtime writes layered over the original container_menu.xml.
//! Both list boxes use the shared row implementation in inventory_driver.
use crate::inventory_driver::{self, ListRowData, ListRows, MAX_VISIBLE_ROWS};
use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};
pub const CONTAINER_MENU_FILE: &str = "menus\\container_menu.xml";
pub const PLAYER_LIST_PATH: &str =
    "ContainerMenu/NOGLOW_BRANCH/CM_ItemsRect/CM_Items_InventoryList";
pub const CONTAINER_LIST_PATH: &str =
    "ContainerMenu/NOGLOW_BRANCH/CM_ContainerRect/CM_Container_InventoryList";
pub const CONTAINER_TITLE_PATH: &str =
    "ContainerMenu/NOGLOW_BRANCH/CM_ContainerRect/CM_ContainerTitle";
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContainerListSide {
    Player,
    Container,
}

#[derive(Debug, Clone)]
pub struct ContainerMenuBuild {
    pub player_rows: ListRows,
    pub container_rows: ListRows,
    container_title: usize,
}

/// The exact executable-owned item template name is passed by the caller.
/// nv-rs records its engine address but does not publish the pointed-to string.
pub fn create_container_menu(
    menu: &mut MenuInstance,
    item_template_name: &str,
    environment: &dyn MenuEnvironment,
) -> Result<(ContainerMenuBuild, Vec<String>), String> {
    let (player_rows, mut warnings) = inventory_driver::create_list_rows(
        menu, PLAYER_LIST_PATH, item_template_name, MAX_VISIBLE_ROWS, environment,
    )?;
    let (container_rows, container_warnings) = inventory_driver::create_list_rows(
        menu, CONTAINER_LIST_PATH, item_template_name, MAX_VISIBLE_ROWS, environment,
    )?;
    warnings.extend(container_warnings);
    let container_title = menu.tile_index(CONTAINER_TITLE_PATH)
        .ok_or_else(|| format!("ContainerMenu title tile not found: {CONTAINER_TITLE_PATH}"))?;
    Ok((ContainerMenuBuild { player_rows, container_rows, container_title }, warnings))
}
/// Resolve the executable-owned ContainerMenu item template from the loaded
/// XML. A candidate is accepted only when it creates named rows under both
/// native list paths; a template that merely exists, or contains no row text,
/// is not enough. Probe on a clone so unsuccessful candidates cannot mutate
/// the menu that the caller will render.
pub fn resolve_container_item_template(
    menu: &MenuInstance,
    environment: &dyn MenuEnvironment,
) -> Result<String, String> {
    let names = menu.template_names().map(str::to_owned).collect::<Vec<_>>();
    let mut viable = Vec::new();
    for name in &names {
        let mut probe = menu.clone();
        let Ok((build, _)) = create_container_menu(&mut probe, name, environment) else {
            continue;
        };
        if build.player_rows.iter().all(|row| row.name.is_some())
            && build.container_rows.iter().all(|row| row.name.is_some())
        {
            viable.push(name.clone());
        }
    }
    match viable.as_slice() {
        [name] => Ok(name.clone()),
        [] => Err(format!(
            "no XML template creates named rows in both ContainerMenu lists; available templates: {}",
            if names.is_empty() { "<none>".to_owned() } else { names.join(", ") },
        )),
        _ => Err(format!(
            "ambiguous ContainerMenu item templates (each binds both lists): {}",
            viable.join(", "),
        )),
    }
}
pub fn set_container_title(menu: &mut MenuInstance, build: &ContainerMenuBuild, title: &str) {
    menu.set_trait_index(build.container_title, "string", MenuValue::Text(title.to_owned()));
}

/// Refresh both lists. Only the active side receives the selection marker.
/// Returns the clamped selected row index for each side.
pub fn update_container_menu(
    menu: &mut MenuInstance,
    build: &ContainerMenuBuild,
    player_items: &[ListRowData<'_>],
    container_items: &[ListRowData<'_>],
    active_side: ContainerListSide,
    selected: usize,
) -> (usize, usize) {
    let player_selected = inventory_driver::update_list_rows(
        menu,
        &build.player_rows,
        player_items,
        (active_side == ContainerListSide::Player).then_some(selected),
    );
    let container_selected = inventory_driver::update_list_rows(
        menu,
        &build.container_rows,
        container_items,
        (active_side == ContainerListSide::Container).then_some(selected),
    );
    (player_selected, container_selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::{EmptyMenuEnvironment, MenuInstance, MenuValue};

    const XML: &str = r#"
<menu name="ContainerMenu">
  <rect name="NOGLOW_BRANCH">
    <rect name="CM_ItemsRect">
      <hotrect name="CM_Items_InventoryList"><x>-15</x><y>60</y><_scroll_delta>24</_scroll_delta></hotrect>
    </rect>
    <rect name="CM_ContainerRect">
      <text name="CM_ContainerTitle"><string>Old title</string></text>
      <hotrect name="CM_Container_InventoryList"><x>-15</x><y>60</y><_scroll_delta>24</_scroll_delta></hotrect>
    </rect>
  </rect>
  <template name="SyntheticContainerRow">
    <image name="ContainerRowRoot"><height>20</height>
      <image name="ContainerRowMarker"><visible>0</visible></image>
      <text name="ListItemText"><string><copy src="parent()" trait="string"/></string></text>
    </image>
  </template>
  <template name="ListItemDecoration">
    <image name="DecorationOnly" />
  </template>
</menu>
"#;
    fn fixture() -> MenuInstance {
        MenuInstance::load(
            CONTAINER_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(CONTAINER_MENU_FILE) {
                    Some((XML.as_bytes().to_vec(), "hand-built ContainerMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        ).unwrap()
    }
    #[test]
    fn resolves_the_only_template_that_binds_both_container_lists() {
        let menu = fixture();
        assert_eq!(
            resolve_container_item_template(&menu, &EmptyMenuEnvironment).unwrap(),
            "syntheticcontainerrow",
        );
    }
    #[test]
    fn creates_rows_under_both_container_menu_list_paths() {
        let mut menu = fixture();
        let template = resolve_container_item_template(&menu, &EmptyMenuEnvironment).unwrap();
        let (build, warnings) = create_container_menu(&mut menu, &template, &EmptyMenuEnvironment).unwrap();
        assert_eq!(build.player_rows.row_roots.len(), MAX_VISIBLE_ROWS);
        assert_eq!(build.container_rows.row_roots.len(), MAX_VISIBLE_ROWS);
        assert!(build.player_rows.row_roots.iter().all(|index| !build.container_rows.row_roots.contains(index)));
        assert!(warnings.is_empty(), "unexpected row binding warnings: {warnings:?}");
    }

    #[test]
    fn title_and_both_lists_update_after_container_counts_change() {
        let mut menu = fixture();
        let template = resolve_container_item_template(&menu, &EmptyMenuEnvironment).unwrap();
        let (build, warnings) = create_container_menu(&mut menu, &template, &EmptyMenuEnvironment).unwrap();
        assert!(warnings.is_empty(), "unexpected row binding warnings: {warnings:?}");
        set_container_title(&mut menu, &build, "Abandoned Shack Safe");
        let player = [ListRowData { name: "Service Rifle", count: 1 }];
        let container = [
            ListRowData { name: "Stimpak", count: 3 },
            ListRowData { name: "Bobby Pin", count: 2 },
        ];
        update_container_menu(
            &mut menu, &build, &player, &container, ContainerListSide::Container, 1,
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(
            evaluated[build.container_title].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Abandoned Shack Safe"),
        );
        assert_eq!(
            evaluated[build.player_rows.row_roots[0]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Service Rifle"),
        );
        assert_eq!(
            evaluated[build.container_rows.row_roots[0]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Stimpak (3)"),
        );
        assert_eq!(
            evaluated[build.container_rows.row_roots[1]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Bobby Pin (2)"),
        );
        assert_eq!(
            evaluated[build.container_rows[1].marker.unwrap()].visible.as_ref().and_then(MenuValue::as_number),
            Some(1.0),
        );
        assert_eq!(
            evaluated[build.player_rows[0].marker.unwrap()].visible.as_ref().and_then(MenuValue::as_number),
            Some(0.0),
        );

        let after_take_one = [ListRowData { name: "Stimpak", count: 2 }, container[1]];
        let after_take_all: [ListRowData<'_>; 0] = [];
        update_container_menu(
            &mut menu, &build, &player, &after_take_one, ContainerListSide::Container, 0,
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(
            evaluated[build.container_rows.row_roots[0]].string.as_ref().map(MenuValue::as_text).as_deref(),
            Some("Stimpak (2)"),
        );
        update_container_menu(
            &mut menu, &build, &player, &after_take_all, ContainerListSide::Container, 0,
        );
        let evaluated = menu.evaluate(&EmptyMenuEnvironment).to_vec();
        assert_eq!(
            evaluated[build.container_rows.row_roots[0]].visible.as_ref().and_then(MenuValue::as_number),
            Some(0.0),
        );
    }
}
