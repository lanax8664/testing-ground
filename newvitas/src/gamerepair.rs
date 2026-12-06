//! Repairing from the Pip-Boy, as the original's [NVForever docs/spec-notes/repair.md §5]:
//! a weapon or a piece of apparel below full condition takes the parts of another of the
//! same kind or of one on its repair list (REPL; with Jury Rigging more), each part used up
//! whole; the condition after is the GECK wiki's "Item Repair Formula" at the player's
//! Repair skill (`fnv_game::repair::merged_condition`).

use crate::gamelayer::GameLayer;
use fnv_sim::FormId;

/// At and above this an item counts as whole [NVForever repair.rs `SHOWN_FULL`: the 99.9 %
/// AddItem gives counts as full].
pub const FULL: f32 = 0.995;

/// A part the item can be repaired with: its id, name, condition, how many of it at that
/// condition, and the item's condition after it goes in.
#[derive(Clone, Debug)]
pub struct Part {
    pub id: u32,
    pub name: String,
    pub condition: f32,
    pub count: i32,
    pub after: f32,
}

/// The repair list of an item: its name, its condition, the parts, the player's Repair.
#[derive(Clone, Debug)]
pub struct RepairView {
    pub item: u32,
    pub name: String,
    pub condition: f32,
    pub parts: Vec<Part>,
    pub skill: f32,
}

impl GameLayer {
    /// The unit of `item` a repair goes into: the one worn or held, else the one in the
    /// worst condition.
    fn repair_target(inv: &fnv_sim::inventory::Inventory, item: FormId) -> Option<fnv_sim::inventory::Extra> {
        let groups: Vec<(fnv_sim::inventory::Extra, i32)> = inv.groups().filter(|(id, _, n)| *id == item && *n > 0).map(|(_, e, n)| (e, n)).collect();
        groups.iter().find(|(e, _)| e.equipped).or_else(|| groups.iter().min_by(|a, b| a.0.condition_or_whole().total_cmp(&b.0.condition_or_whole()))).map(|(e, _)| *e)
    }

    /// What `item` (a weapon or apparel the player carries) can be repaired with, or None
    /// for an item that is neither or not carried.
    pub fn repair_view(&mut self, item: u32) -> Option<RepairView> {
        let GameLayer::Running(g, ..) = self else { return None };
        let id = FormId(item);
        let forms = g.world.forms;
        let it = forms.item(id)?;
        if !matches!(it.kind, fnv_sim::forms::ItemKind::Weapon | fnv_sim::forms::ItemKind::Armor) || it.health.is_none() {
            return None;
        }
        let (target, groups) = {
            let inv = g.world.inventory_mut(FormId::PLAYER_REF).ok()?;
            (Self::repair_target(inv, id)?, inv.groups().collect::<Vec<_>>())
        };
        let carried: Vec<FormId> = groups.iter().map(|g| g.0).collect();
        let list = g.player_repair_list(id, carried);
        let skill = g.actor_value_now(FormId::PLAYER_REF, fnv_game::actor_values::REPAIR) as f32;
        let settings = fnv_game::repair::MergeSettings::from_settings(|n| {
            let v = g.setting_number(n, -1.0);
            (v >= 0.0).then_some(v as f32)
        });
        let condition = target.condition_or_whole();
        let mut parts: Vec<Part> = Vec::new();
        for (pid, extra, n) in &groups {
            if !(*pid == id || list.contains(pid)) || extra.equipped || *n <= 0 {
                continue;
            }
            // The unit being repaired is no part of itself: another unit of its group is.
            let n = if *pid == id && *extra == target { n - 1 } else { *n };
            let c = extra.condition_or_whole();
            if n <= 0 || c >= FULL {
                continue;
            }
            let name = forms.get(*pid).and_then(|f| f.name.clone()).filter(|x| !x.trim().is_empty()).unwrap_or_else(|| g.data.name(*pid));
            let after = fnv_game::repair::merged_condition(&settings, condition, c, skill);
            parts.push(Part { id: pid.0, name, condition: c, count: n, after });
        }
        parts.sort_by(|a, b| a.name.cmp(&b.name).then(b.condition.total_cmp(&a.condition)));
        let name = forms.get(id).and_then(|f| f.name.clone()).unwrap_or_else(|| g.data.name(id));
        Some(RepairView { item, name, condition, parts, skill })
    }

    /// Repairs `item` with one `part` at `condition`: the part is used up, the item's unit
    /// takes the merged condition. Its condition before and after.
    pub fn repair_with(&mut self, item: u32, part: u32, condition: f32) -> Option<(f32, f32)> {
        let view = self.repair_view(item)?;
        let p = view.parts.iter().find(|p| p.id == part && (p.condition - condition).abs() < 1e-4)?.clone();
        let GameLayer::Running(g, ..) = self else { return None };
        let inv = g.world.inventory_mut(FormId::PLAYER_REF).ok()?;
        let target = Self::repair_target(inv, FormId(item))?;
        let taken: i32 = inv.take_at(FormId(part), 1, fnv_sim::inventory::Pick::at(Some(p.condition))).iter().map(|(_, n)| n).sum();
        if taken < 1 {
            return None;
        }
        // The target's group may have shrunk by the part (another unit of it): its unit
        // still carries the same extra data.
        if !inv.set_condition_one(FormId(item), target, p.after) {
            return None;
        }
        Some((view.condition, p.after))
    }
}

/// A repair a vendor does for caps [NVForever repair.md §2-§4: `vendor.ShowRepairMenu`]: the
/// player's weapons and armour below full condition, each with what the vendor asks (the
/// vendor's Repair skill sets how far it can mend).
pub struct RepairService {
    pub vendor: u32,
    pub vendor_name: String,
    pub skill: f32,
    pub rows: Vec<ServiceRow>,
    pub sel: usize,
    pub msg: String,
}

#[derive(Clone, Debug)]
pub struct ServiceRow {
    pub item: u32,
    pub extra: fnv_sim::inventory::Extra,
    pub name: String,
    pub count: i32,
    pub condition: f32,
    /// The condition it would be raised to and its cost in caps; None: beyond the vendor.
    pub quote: Option<(f32, u32)>,
}

impl GameLayer {
    /// A repair service a dialogue asked for (ShowRepairMenu), opened.
    pub fn take_repair_service(&mut self) -> Option<RepairService> {
        let req = {
            let g = self.game_mut()?;
            if g.repair_requests.is_empty() {
                return None;
            }
            g.repair_requests.remove(0)
        };
        let vendor_name = self.ref_name(req.vendor.0);
        let mut svc = RepairService { vendor: req.vendor.0, vendor_name, skill: 0.0, rows: Vec::new(), sel: 0, msg: String::new() };
        self.repair_service_rows(&mut svc);
        if let Some(g) = self.game_mut() {
            g.open_menu(fnv_game::repair::REPAIR_SERVICES_MENU);
        }
        crate::info!("Repair service: {} (Repair {:.0}): {} items below full condition", svc.vendor_name, svc.skill, svc.rows.len());
        Some(svc)
    }

    /// The player's gear the vendor lists now, with its quotes.
    pub fn repair_service_rows(&mut self, svc: &mut RepairService) {
        let GameLayer::Running(g, ..) = self else { return };
        use fnv_game::repair::{vendor_lists, vendor_quote, Gear, Quote, RepairSettings};
        let vendor = FormId(svc.vendor);
        svc.skill = g.actor_value_now(vendor, fnv_game::actor_values::REPAIR) as f32;
        let settings = RepairSettings::from_settings(|n| {
            let v = g.setting_number(n, -1.0);
            (v >= 0.0).then_some(v as f32)
        });
        let groups: Vec<(FormId, fnv_sim::inventory::Extra, i32)> = match g.world.inventory_mut(FormId::PLAYER_REF) {
            Ok(inv) => inv.groups().collect(),
            Err(_) => return,
        };
        let forms = g.world.forms;
        let mut rows = Vec::new();
        for (id, extra, n) in groups {
            let Some(it) = forms.item(id) else { continue };
            let gear = match it.kind {
                fnv_sim::forms::ItemKind::Weapon => Gear::Weapon,
                fnv_sim::forms::ItemKind::Armor => Gear::Armor,
                _ => continue,
            };
            let condition = extra.condition_or_whole();
            // An armour's own DT is not read here: a piece with health is listed.
            if n <= 0 || !vendor_lists(gear, it.health, Some(1.0), condition) {
                continue;
            }
            let quote = match vendor_quote(&settings, it.value.unwrap_or(0), condition, svc.skill) {
                Quote::Repair { to, cost } => Some((to, cost)),
                Quote::Beyond => None,
            };
            let name = forms.get(id).and_then(|f| f.name.clone()).filter(|x| !x.trim().is_empty()).unwrap_or_else(|| g.data.name(id));
            rows.push(ServiceRow { item: id.0, extra, name, count: n, condition, quote });
        }
        rows.sort_by(|a, b| a.name.cmp(&b.name).then(a.condition.total_cmp(&b.condition)));
        svc.sel = svc.sel.min(rows.len().saturating_sub(1));
        svc.rows = rows;
    }

    /// The player's caps (the service screen shows them).
    pub fn service_caps(&mut self) -> u32 {
        let Some(g) = self.game_mut() else { return 0 };
        g.world.item_count(FormId::PLAYER_REF, fnv_game::repair::CAPS).unwrap_or(0).max(0) as u32
    }

    /// The vendor mends the selected item for its price.
    pub fn repair_service_pay(&mut self, svc: &mut RepairService) {
        let Some(row) = svc.rows.get(svc.sel).cloned() else { return };
        let Some((to, cost)) = row.quote else {
            svc.msg = format!("{} cannot mend that any further.", svc.vendor_name);
            return;
        };
        let caps = self.service_caps();
        if caps < cost {
            svc.msg = "You cannot afford that.".into();
            return;
        }
        let Some(g) = self.game_mut() else { return };
        let vendor = FormId(svc.vendor);
        let _ = g.world.remove_item(FormId::PLAYER_REF, fnv_game::repair::CAPS, cost as i32);
        let _ = g.world.add_item(vendor, fnv_game::repair::CAPS, cost as i32);
        let ok = g.world.inventory_mut(FormId::PLAYER_REF).is_ok_and(|inv| inv.set_condition_one(FormId(row.item), row.extra, to));
        svc.msg = if ok { format!("{} mended for {cost} caps.", row.name) } else { "It could not be mended.".into() };
        crate::info!("Repair service: {} {:.0}% -> {:.0}% for {cost} caps ({})", row.name, row.condition * 100.0, to * 100.0, svc.vendor_name);
        self.repair_service_rows(svc);
    }

    /// The service screen closes: the menu is let go.
    pub fn repair_service_close(&mut self) {
        if let Some(g) = self.game_mut() {
            if g.menu == Some(fnv_game::repair::REPAIR_SERVICES_MENU) {
                g.close_menu();
            }
        }
    }
}

/// The service screen: the rows with their quotes.
pub fn draw_service(ui: &mut nvv_render::ui::Ui, svc: &RepairService, caps: u32) {
    use nvv_render::ui::{Align, AMBER};
    let dim = [AMBER[0], AMBER[1], AMBER[2], 0.55];
    ui.rect(0.0, 0.0, 960.0, 544.0, [0.0, 0.0, 0.0, 0.88]);
    ui.text(7, 480.0, 14.0, 1.0, AMBER, Align::Center, &format!("REPAIR - {}", svc.vendor_name.to_uppercase()));
    ui.text(3, 920.0, 18.0, 0.9, AMBER, Align::Right, &format!("Caps {caps}"));
    ui.text(3, 40.0, 18.0, 0.9, dim, Align::Left, &format!("Their Repair skill {:.0}", svc.skill));
    if svc.rows.is_empty() {
        ui.text(3, 480.0, 240.0, 1.0, dim, Align::Center, "You carry nothing that needs mending.");
    }
    let per = 12usize;
    let first = svc.sel.saturating_sub(per - 1).min(svc.rows.len().saturating_sub(per));
    for (j, r) in svc.rows.iter().enumerate().skip(first).take(per) {
        let y = 70.0 + (j - first) as f32 * 32.0;
        if j == svc.sel {
            ui.rect(30.0, y - 4.0, 900.0, 30.0, [AMBER[0], AMBER[1], AMBER[2], 0.25]);
        }
        let n = if r.count > 1 { format!(" x{}", r.count) } else { String::new() };
        let col = if r.quote.is_some() { AMBER } else { dim };
        ui.text(3, 44.0, y, 0.95, col, Align::Left, &format!("{}{n}", r.name));
        ui.text(3, 560.0, y, 0.95, col, Align::Right, &format!("{:.0}%", r.condition * 100.0));
        let price = match r.quote {
            Some((to, cost)) => format!("-> {:.0}%   {cost} caps", to * 100.0),
            None => "beyond their skill".to_string(),
        };
        ui.text(3, 916.0, y, 0.95, col, Align::Right, &price);
    }
    ui.text(3, 480.0, 470.0, 0.9, AMBER, Align::Center, &svc.msg);
    ui.text(3, 480.0, 508.0, 0.85, AMBER, Align::Center, "UP/DOWN) Choose  X) Repair  O) Leave");
}
