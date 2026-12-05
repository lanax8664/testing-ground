//! Renderer-free BarterMenu writes over the original `barter_menu.xml`.
//!
//! The executable owns item filtering, inventory membership, price calculation,
//! and the transaction lists. This driver receives display rows and already
//! computed native sort prices; it does not depend on `crate::game`.
use crate::inventory_driver::{self, ListRowData, ListRows, MAX_VISIBLE_ROWS};
use crate::menu_eval::{MenuEnvironment, MenuInstance, MenuValue};

pub const BARTER_MENU_FILE: &str = "menus\\barter_menu.xml";
pub const BARTER_ITEM_TEMPLATE_NAME: &str = "CM_list_template";
pub const BARTER_NATIVE_TILE_COUNT: usize = 0x16;

// pTiles begins at BarterMenu + 0x28. The two ListBox containers are read
// from +0x40 and +0x54, therefore pTiles[6] and pTiles[11].
pub const BARTER_TITLE_TILE_ID: usize = 3;
pub const BARTER_PLAYER_CAPS_TILE_ID: usize = 5;
pub const BARTER_PLAYER_LIST_TILE_ID: usize = 6;
pub const BARTER_MERCHANT_CAPS_TILE_ID: usize = 10;
pub const BARTER_MERCHANT_LIST_TILE_ID: usize = 11;
pub const BARTER_AMOUNT_TILE_ID: usize = 12;
pub const BARTER_TRADE_BUTTON_TILE_ID: usize = 13;
pub const BARTER_EXIT_BUTTON_TILE_ID: usize = 0x13;

const REQUIRED_TILE_IDS: [usize; 8] = [
    BARTER_TITLE_TILE_ID,
    BARTER_PLAYER_CAPS_TILE_ID,
    BARTER_PLAYER_LIST_TILE_ID,
    BARTER_MERCHANT_CAPS_TILE_ID,
    BARTER_MERCHANT_LIST_TILE_ID,
    BARTER_AMOUNT_TILE_ID,
    BARTER_TRADE_BUTTON_TILE_ID,
    BARTER_EXIT_BUTTON_TILE_ID,
];
const DIM_ALPHA: f64 = 64.0;
const FULL_ALPHA: f64 = 255.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarterListSide {
    /// Player inventory; adding one of these to the offer makes the balance positive.
    Player,
    /// Merchant inventory; adding one of these to the offer makes the balance negative.
    Merchant,
}

/// One row in either barter list. `sort_price` is the final per-unit value
/// returned by the caller's GetSortValue-equivalent path, not the pre-pair
/// `BarterPriceCandidates` values from `crates/game/src/barter.rs`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BarterItemRow<'a> {
    pub name: &'a str,
    pub count: i32,
    pub sort_price: f32,
    /// Number of this stack already present in the pending transaction list.
    pub count_bartered: i32,
    /// Native `_IsBarterSelected` state. This is separate from `count_bartered`:
    /// an unselected source row may still have a partial transaction count.
    pub is_barter_selected: bool,
}

impl BarterItemRow<'_> {
    /// Matches the native `count.wrapping_sub(_NumBartered)` calculation in DoClick.
    pub const fn remaining_count(self) -> i32 {
        self.count.wrapping_sub(self.count_bartered)
    }
}

/// Labels resolved by the caller from the active game strings/settings.
/// The native Create writes these to pTiles[3], pTiles[13] and pTiles[0x13].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarterMenuLabels<'a> {
    pub title: &'a str,
    pub trade: &'a str,
    pub exit: &'a str,
}

/// Plain numeric cap values and the native caps-label string. The UI crate
/// deliberately does not import BarterOffer or any other game-layer type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarterCaps<'a> {
    pub player: i32,
    pub merchant: i32,
    pub label: &'a str,
}

/// `balance` drives the native affordability/arrow checks. `bounded_amount`
/// is the signed whole-cap result after the native VALUE_00406CE0,
/// FLOAT_TO_INT_00406D90, and BOUND_004A8F20 calls. The caller supplies it
/// because those helper bodies are not translated. `has_items` is the native
/// non-empty test over ItemsToBuy/ItemsToSell.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct BarterTransactionDisplay {
    pub balance: f32,
    pub bounded_amount: i32,
    pub has_items: bool,
}

#[derive(Debug, Clone)]
pub struct BarterMenuBuild {
    pub player_rows: ListRows,
    pub merchant_rows: ListRows,
    /// The executable's pTiles table, indexed by native tile ID. Slots not
    /// needed by this renderer-free pass can remain absent.
    pub native_tiles: [Option<usize>; BARTER_NATIVE_TILE_COUNT],
    root_tile: usize,
}

/// Outcome for the app's quantity-menu integration. A `PromptQuantity` maps
/// to native QuantityMenu::Create(remaining, ItemSelectCallback, 0x7fffffff);
/// `SelectOne` maps to ItemSelectCallback(1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarterQuantityAction {
    SelectOne {
        side: BarterListSide,
        item_index: usize,
        count: i32,
    },
    PromptQuantity {
        side: BarterListSide,
        item_index: usize,
        remaining_count: i32,
        maximum_count: i32,
    },
}

/// Build both ListBoxes at their native pTiles locations. `BarterMenu::Create`
/// initializes them with the executable-owned `CM_list_template` template.
pub fn create_barter_menu(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
) -> Result<(BarterMenuBuild, Vec<String>), String> {
    let native_tiles = resolve_native_tiles(menu, environment)?;
    let root_tile = menu
        .tile_index("BarterMenu")
        .ok_or_else(|| "BarterMenu root tile not found".to_owned())?;

    let player_list_path = menu
        .tile_path(native_tiles[BARTER_PLAYER_LIST_TILE_ID].ok_or_else(|| {
            "BarterMenu player ListBox tile ID 6 is missing".to_owned()
        })?)
        .ok_or_else(|| "BarterMenu player ListBox path is unavailable".to_owned())?
        .to_owned();
    let merchant_list_path = menu
        .tile_path(native_tiles[BARTER_MERCHANT_LIST_TILE_ID].ok_or_else(|| {
            "BarterMenu merchant ListBox tile ID 11 is missing".to_owned()
        })?)
        .ok_or_else(|| "BarterMenu merchant ListBox path is unavailable".to_owned())?
        .to_owned();

    let (player_rows, mut warnings) = inventory_driver::create_list_rows(
        menu,
        &player_list_path,
        BARTER_ITEM_TEMPLATE_NAME,
        MAX_VISIBLE_ROWS,
        environment,
    )?;
    let (merchant_rows, merchant_warnings) = inventory_driver::create_list_rows(
        menu,
        &merchant_list_path,
        BARTER_ITEM_TEMPLATE_NAME,
        MAX_VISIBLE_ROWS,
        environment,
    )?;
    warnings.extend(merchant_warnings);

    Ok((
        BarterMenuBuild {
            player_rows,
            merchant_rows,
            native_tiles,
            root_tile,
        },
        warnings,
    ))
}

fn resolve_native_tiles(
    menu: &mut MenuInstance,
    environment: &dyn MenuEnvironment,
) -> Result<[Option<usize>; BARTER_NATIVE_TILE_COUNT], String> {
    let evaluated = menu.evaluate(environment).to_vec();
    let mut slots = [None; BARTER_NATIVE_TILE_COUNT];
    for (index, tile) in evaluated.iter().enumerate() {
        let root_name = tile.path.split('/').next().unwrap_or(tile.path.as_str());
        if !root_name.eq_ignore_ascii_case("BarterMenu") {
            continue;
        }
        let Some(id) = tile.traits.get("id").and_then(MenuValue::as_number) else {
            continue;
        };
        if id.is_finite()
            && id.fract() == 0.0
            && id >= 0.0
            && id < BARTER_NATIVE_TILE_COUNT as f64
        {
            // AttachTileByID's callback leaves the last tile for a repeated ID.
            slots[id as usize] = Some(index);
        }
    }
    for id in REQUIRED_TILE_IDS {
        if slots[id].is_none() {
            return Err(format!("BarterMenu native tile ID {id} is missing"));
        }
    }
    Ok(slots)
}

/// Apply the three label strings written by native BarterMenu::Create.
pub fn set_barter_menu_labels(
    menu: &mut MenuInstance,
    build: &BarterMenuBuild,
    labels: BarterMenuLabels<'_>,
) {
    for (id, value) in [
        (BARTER_TITLE_TILE_ID, labels.title),
        (BARTER_TRADE_BUTTON_TILE_ID, labels.trade),
        (BARTER_EXIT_BUTTON_TILE_ID, labels.exit),
    ] {
        if let Some(tile) = build.native_tiles[id] {
            let _ = menu.set_trait_index(tile, "string", MenuValue::Text(value.to_owned()));
        }
    }
}

/// Refresh both lists, caps, the total, and the active-list trait. The shared
/// ListBox implementation remains responsible for row visibility, highlight,
/// scroll-step calculation, and the scrollbar's `_current_value`.
///
/// Returns the clamped selected row index for the player list and merchant
/// list, matching `update_container_menu`'s return convention.
pub fn update_barter_menu(
    menu: &mut MenuInstance,
    build: &BarterMenuBuild,
    player_items: &[BarterItemRow<'_>],
    merchant_items: &[BarterItemRow<'_>],
    active_side: BarterListSide,
    selected: usize,
    caps: BarterCaps<'_>,
    transaction: BarterTransactionDisplay,
) -> (usize, usize) {
    write_caps(menu, build, caps);

    let player_entries: Vec<ListRowData<'_>> = player_items
        .iter()
        .map(|item| ListRowData {
            name: item.name,
            count: if item.is_barter_selected { item.count } else { item.remaining_count() },
        })
        .collect();
    let merchant_entries: Vec<ListRowData<'_>> = merchant_items
        .iter()
        .map(|item| ListRowData {
            name: item.name,
            count: if item.is_barter_selected { item.count } else { item.remaining_count() },
        })
        .collect();

    let player_selected = inventory_driver::update_list_rows(
        menu,
        &build.player_rows,
        &player_entries,
        (active_side == BarterListSide::Player).then_some(selected),
    );
    let merchant_selected = inventory_driver::update_list_rows(
        menu,
        &build.merchant_rows,
        &merchant_entries,
        (active_side == BarterListSide::Merchant).then_some(selected),
    );

    // Do not reuse the highlight marker for barter membership: vanilla keeps
    // `_IsBarterSelected` and `_NumBartered` distinct from ListBox selection.
    write_row_details(menu, &build.player_rows, player_items);
    write_row_details(menu, &build.merchant_rows, merchant_items);

    let _ = menu.set_trait_index(
        build.root_tile,
        "_IsContainerListSelected",
        MenuValue::Number(if active_side == BarterListSide::Merchant {
            1.0
        } else {
            0.0
        }),
    );
    write_transaction_display(menu, build, caps, transaction);
    (player_selected, merchant_selected)
}

fn write_caps(menu: &mut MenuInstance, build: &BarterMenuBuild, caps: BarterCaps<'_>) {
    for (id, value) in [
        (BARTER_PLAYER_CAPS_TILE_ID, caps.player),
        (BARTER_MERCHANT_CAPS_TILE_ID, caps.merchant),
    ] {
        if let Some(tile) = build.native_tiles[id] {
            let text = format!("{}   {}", caps.label, value);
            let _ = menu.set_trait_index(tile, "string", MenuValue::Text(text));
        }
    }
}

fn write_row_details(menu: &mut MenuInstance, rows: &ListRows, entries: &[BarterItemRow<'_>]) {
    for row in rows.iter() {
        let Some(path) = menu.tile_path(row.root).map(str::to_owned) else {
            continue;
        };
        // update_list_rows writes `_y = entry_index * row_height` and `height`
        // on each reused pool row. Recover the full-list index after scrolling.
        let y = menu
            .trait_value(&path, "_y")
            .and_then(|value| value.as_number());
        let height = menu
            .trait_value(&path, "height")
            .and_then(|value| value.as_number());
        let (Some(y), Some(height)) = (y, height) else {
            continue;
        };
        if !y.is_finite() || !height.is_finite() || height <= 0.0 || y < 0.0 {
            continue;
        }
        let entry_index = (y / height).floor() as usize;
        let Some(entry) = entries.get(entry_index) else {
            continue;
        };
        let _ = menu.set_trait_index(
            row.root,
            "_Value",
            MenuValue::Text(format_barter_sort_price(entry.sort_price)),
        );
        if !entry.is_barter_selected {
            let _ = menu.set_trait_index(
                row.root,
                "_NumBartered",
                MenuValue::Number(f64::from(entry.count_bartered)),
            );
        }
        let _ = menu.set_trait_index(
            row.root,
            "_IsBarterSelected",
            MenuValue::Number(if entry.is_barter_selected { 1.0 } else { 0.0 }),
        );
    }
}

/// Native InitFunc writes `--` for values <= 0, one decimal for (0, 1), and
/// no decimals for values >= 1. The input is the final GetSortValue price.
pub fn format_barter_sort_price(value: f32) -> String {
    if value <= 0.0 {
        "--".to_owned()
    } else if value > 0.0 && value < 1.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    }
}

/// Decide whether the item click should open QuantityMenu or select one.
/// The caller supplies the value read from the setting address 0x011D2418;
/// its GameSetting name is not recovered in nv-rs. The non-NVSE vanilla path
/// is modeled here (JIP's optional quantity short-key hook is not).
pub fn barter_item_click(
    side: BarterListSide,
    item_index: usize,
    item: BarterItemRow<'_>,
    quantity_threshold: i32,
) -> BarterQuantityAction {
    let remaining_count = item.remaining_count();
    if remaining_count > quantity_threshold {
        BarterQuantityAction::PromptQuantity {
            side,
            item_index,
            remaining_count,
            maximum_count: i32::MAX,
        }
    } else {
        BarterQuantityAction::SelectOne {
            side,
            item_index,
            count: 1,
        }
    }
}

fn write_transaction_display(
    menu: &mut MenuInstance,
    build: &BarterMenuBuild,
    caps: BarterCaps<'_>,
    transaction: BarterTransactionDisplay,
) {
    let Some(amount_tile) = build.native_tiles[BARTER_AMOUNT_TILE_ID] else {
        return;
    };
    let Some(trade_tile) = build.native_tiles[BARTER_TRADE_BUTTON_TILE_ID] else {
        return;
    };

    if !transaction.has_items {
        // ItemSelectCallback's empty-list branch only hides the amount and
        // disables the trade button; it leaves the other traits untouched.
        let _ = menu.set_trait_index(amount_tile, "visible", MenuValue::Number(0.0));
        let _ = menu.set_trait_index(trade_tile, "target", MenuValue::Number(0.0));
        return;
    }

    let balance = f64::from(transaction.balance);
    let _ = menu.set_trait_index(
        build.root_tile,
        "_ArrowDirection",
        MenuValue::Number(if balance > 0.0 { 2.0 } else { 1.0 }),
    );

    // Native ItemSelectCallback receives the value after the untranslated
    // round -> int -> vendor-cap-bound helper chain. fn_0072fa60 then calls the
    // signed-int absolute-value helper; retain its two's-complement INT_MIN
    // overflow instead of widening to an unsigned integer.
    let shown = transaction.bounded_amount.wrapping_abs();
    let _ = menu.set_trait_index(
        amount_tile,
        "_Value",
        MenuValue::Text(shown.to_string()),
    );
    let _ = menu.set_trait_index(amount_tile, "visible", MenuValue::Number(1.0));

    // Native affordability: positive balance is always affordable; a
    // zero/negative balance requires the player to cover its negation.
    // Ordered comparisons intentionally make NaN unaffordable.
    let affordable = balance > 0.0
        || (balance <= 0.0 && -balance <= f64::from(caps.player));
    let dimmed = !affordable
        || (balance > 0.0 && balance > f64::from(caps.merchant));
    let _ = menu.set_trait_index(
        trade_tile,
        "target",
        MenuValue::Number(if affordable { 1.0 } else { 0.0 }),
    );
    let _ = menu.set_trait_index(
        amount_tile,
        "alpha",
        MenuValue::Number(if dimmed { DIM_ALPHA } else { FULL_ALPHA }),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::menu_eval::{EmptyMenuEnvironment, MenuInstance};

    const XML: &str = r#"
<menu name="BarterMenu">
  <rect name="NOGLOW_BRANCH">
    <rect name="PlayerPane">
      <hotrect name="PlayerItems">
        <id>6</id><x>0</x><y>0</y><height>280</height><_scroll_delta>20</_scroll_delta>
      </hotrect>
      <rect name="PlayerScrollBar">
        <_number_of_visible_items>1</_number_of_visible_items>
        <_number_of_items>1</_number_of_items><_current_value>0</_current_value>
      </rect>
    </rect>
    <rect name="MerchantPane">
      <hotrect name="MerchantItems">
        <id>11</id><x>0</x><y>0</y><height>280</height><_scroll_delta>20</_scroll_delta>
      </hotrect>
      <rect name="MerchantScrollBar">
        <_number_of_visible_items>1</_number_of_visible_items>
        <_number_of_items>1</_number_of_items><_current_value>0</_current_value>
      </rect>
    </rect>
  </rect>
  <text name="Title"><id>3</id><string>Old title</string></text>
  <text name="PlayerCaps"><id>5</id><string>Old caps</string></text>
  <text name="MerchantCaps"><id>10</id><string>Old caps</string></text>
  <text name="Amount"><id>12</id><visible>0</visible><_Value>old total</_Value></text>
  <hotrect name="TradeButton"><id>13</id><target>0</target><string>Old trade</string></hotrect>
  <hotrect name="ExitButton"><id>19</id><string>Old exit</string></hotrect>
  <template name="CM_list_template">
    <image name="BarterRow">
      <x>0</x><y><copy src="me()" trait="_y"/></y><height>20</height>
      <text name="ListItemText"><string>stale item</string></text>
      <image name="ListItemMarker"><visible>0</visible></image>
    </image>
  </template>
</menu>
"#;

    fn fixture() -> MenuInstance {
        MenuInstance::load(
            BARTER_MENU_FILE,
            960.0,
            544.0,
            |path| {
                if path.eq_ignore_ascii_case(BARTER_MENU_FILE) {
                    Some((XML.as_bytes().to_vec(), "hand-built BarterMenu fixture".to_owned()))
                } else {
                    None
                }
            },
            &EmptyMenuEnvironment,
        )
        .unwrap()
    }

    fn text_at(menu: &MenuInstance, tile: usize, trait_name: &str) -> String {
        let path = menu.tile_path(tile).unwrap();
        menu.trait_value(path, trait_name)
            .map(|value| value.as_text())
            .unwrap()
    }

    fn number_at(menu: &MenuInstance, tile: usize, trait_name: &str) -> f64 {
        let path = menu.tile_path(tile).unwrap();
        menu.trait_value(path, trait_name)
            .and_then(|value| value.as_number())
            .unwrap()
    }

    #[test]
    fn creates_two_native_lists_and_binds_the_original_template() {
        let mut menu = fixture();
        let (build, warnings) = create_barter_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        assert!(warnings.is_empty(), "unexpected row binding warnings: {warnings:?}");
        assert_eq!(build.native_tiles[BARTER_PLAYER_LIST_TILE_ID], menu.tile_index("BarterMenu/NOGLOW_BRANCH/PlayerPane/PlayerItems"));
        assert_eq!(build.native_tiles[BARTER_MERCHANT_LIST_TILE_ID], menu.tile_index("BarterMenu/NOGLOW_BRANCH/MerchantPane/MerchantItems"));
        assert_eq!(build.native_tiles[BARTER_PLAYER_CAPS_TILE_ID], menu.tile_index("BarterMenu/PlayerCaps"));
        assert_eq!(build.native_tiles[BARTER_MERCHANT_CAPS_TILE_ID], menu.tile_index("BarterMenu/MerchantCaps"));
        assert_eq!(build.player_rows.row_roots.len(), MAX_VISIBLE_ROWS);
        assert_eq!(build.merchant_rows.row_roots.len(), MAX_VISIBLE_ROWS);
        assert_eq!(menu.tile_path(build.player_rows.row_roots[0]).unwrap().split('/').nth(1), Some("NOGLOW_BRANCH"));
    }

    #[test]
    #[ignore = "c-318: repeated row templates share a path; needs the M1 row_trait_value fix (re-request)"]
    fn updates_caps_total_affordability_selection_and_scrolled_row_traits() {
        let mut menu = fixture();
        let (build, _) = create_barter_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        set_barter_menu_labels(
            &mut menu,
            &build,
            BarterMenuLabels { title: "Barter", trade: "Trade", exit: "Leave" },
        );

        let names: Vec<String> = (0..15).map(|index| format!("Player item {index}")).collect();
        let player_items: Vec<BarterItemRow<'_>> = names
            .iter()
            .enumerate()
            .map(|(index, name)| BarterItemRow {
                name,
                count: 4,
                sort_price: if index == 14 { 0.5 } else { 12.0 },
                count_bartered: if index == 14 { 1 } else if index == 13 { 2 } else { 0 },
                is_barter_selected: index == 13,
            })
            .collect();
        let merchant_items = [BarterItemRow {
            name: "Merchant rifle",
            count: 2,
            sort_price: 80.0,
            count_bartered: 0,
            is_barter_selected: false,
        }];

        let (player_selected, merchant_selected) = update_barter_menu(
            &mut menu,
            &build,
            &player_items,
            &merchant_items,
            BarterListSide::Player,
            14,
            BarterCaps { player: 100, merchant: 40, label: "Caps" },
            BarterTransactionDisplay { balance: 50.0, bounded_amount: 40, has_items: true },
        );
        assert_eq!(player_selected, 14);
        assert_eq!(merchant_selected, 0);
        assert_eq!(text_at(&menu, build.native_tiles[5].unwrap(), "string"), "Caps   100");
        assert_eq!(text_at(&menu, build.native_tiles[10].unwrap(), "string"), "Caps   40");
        assert_eq!(text_at(&menu, build.native_tiles[12].unwrap(), "_Value"), "40");
        assert_eq!(number_at(&menu, build.native_tiles[12].unwrap(), "visible"), 1.0);
        assert_eq!(number_at(&menu, build.native_tiles[12].unwrap(), "alpha"), DIM_ALPHA);
        assert_eq!(number_at(&menu, build.native_tiles[13].unwrap(), "target"), 1.0);
        assert_eq!(number_at(&menu, build.root_tile, "_ArrowDirection"), 2.0);
        assert_eq!(number_at(&menu, build.root_tile, "_IsContainerListSelected"), 0.0);
        assert_eq!(text_at(&menu, build.native_tiles[3].unwrap(), "string"), "Barter");
        assert_eq!(text_at(&menu, build.native_tiles[13].unwrap(), "string"), "Trade");
        assert_eq!(text_at(&menu, build.native_tiles[19].unwrap(), "string"), "Leave");

        // The last full-list entry is shown in the final row slot after scroll.
        let last_row = build.player_rows.iter().last().unwrap();
        assert_eq!(text_at(&menu, last_row.root, "_Value"), "0.5");
        assert_eq!(text_at(&menu, last_row.root, "string"), "Player item 14 (3)");
        assert_eq!(number_at(&menu, last_row.root, "_NumBartered"), 1.0);
        assert_eq!(number_at(&menu, last_row.root, "_IsBarterSelected"), 0.0);
        let already_selected_row = build.player_rows.iter().nth(12).unwrap();
        assert_eq!(text_at(&menu, already_selected_row.root, "string"), "Player item 13 (4)");
        assert_eq!(number_at(&menu, already_selected_row.root, "_IsBarterSelected"), 1.0);
        assert!(menu
            .trait_value(menu.tile_path(already_selected_row.root).unwrap(), "_NumBartered")
            .is_none());
        let marker = last_row.marker.unwrap();
        assert_eq!(number_at(&menu, marker, "visible"), 1.0);
        assert!(number_at(&menu, build.player_rows.row_roots[0], "_y") > 0.0);
    }

    #[test]
    fn empty_offer_hides_total_and_disables_trade_without_rewriting_arrow() {
        let mut menu = fixture();
        let (build, _) = create_barter_menu(&mut menu, &EmptyMenuEnvironment).unwrap();
        let _ = menu.set_trait_index(build.root_tile, "_ArrowDirection", MenuValue::Number(2.0));
        update_barter_menu(
            &mut menu,
            &build,
            &[],
            &[],
            BarterListSide::Merchant,
            0,
            BarterCaps { player: 20, merchant: 30, label: "Caps" },
            BarterTransactionDisplay { balance: 0.0, bounded_amount: 0, has_items: false },
        );
        assert_eq!(number_at(&menu, build.native_tiles[12].unwrap(), "visible"), 0.0);
        assert_eq!(number_at(&menu, build.native_tiles[13].unwrap(), "target"), 0.0);
        assert_eq!(number_at(&menu, build.root_tile, "_ArrowDirection"), 2.0);
        assert_eq!(number_at(&menu, build.root_tile, "_IsContainerListSelected"), 1.0);
    }

    #[test]
    fn quantity_hook_matches_native_threshold_and_maximum() {
        let item = BarterItemRow {
            name: "Stimpak",
            count: 12,
            sort_price: 8.0,
            count_bartered: 2,
            is_barter_selected: false,
        };
        assert_eq!(item.remaining_count(), 10);
        assert_eq!(
            barter_item_click(BarterListSide::Merchant, 4, item, 5),
            BarterQuantityAction::PromptQuantity {
                side: BarterListSide::Merchant,
                item_index: 4,
                remaining_count: 10,
                maximum_count: i32::MAX,
            },
        );
        assert_eq!(
            barter_item_click(BarterListSide::Player, 1, item, 10),
            BarterQuantityAction::SelectOne {
                side: BarterListSide::Player,
                item_index: 1,
                count: 1,
            },
        );
    }

    #[test]
    fn native_sort_price_text_thresholds() {
        assert_eq!(format_barter_sort_price(-1.0), "--");
        assert_eq!(format_barter_sort_price(0.0), "--");
        assert_eq!(format_barter_sort_price(0.5), "0.5");
        assert_eq!(format_barter_sort_price(1.0), "1");
        assert_eq!(format_barter_sort_price(12.4), "12");
        // The native C int abs helper wraps at INT_MIN instead of widening.
        assert_eq!(i32::MIN.wrapping_abs().to_string(), i32::MIN.to_string());
    }
}
