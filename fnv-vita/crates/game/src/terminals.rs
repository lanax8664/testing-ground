//! TRM1 zero-copy terminal data and fixed-capacity ComputersMenu session state.
//!
//! The PC baker writes TRM1; this reader borrows the byte buffer and performs no
//! allocation. Session transitions and returned actions are bounded and allocation-free.

const HEADER_SIZE: usize = 28;
const TERMINAL_ROW_SIZE: usize = 28;
const ITEM_ROW_SIZE: usize = 36;
const CONDITION_ROW_SIZE: usize = 28;
const NONE: u32 = u32::MAX;
/// Synthetic row emitted after submenu items. It is not an index into the item table.
pub const TERMINAL_BACK_ITEM: u16 = u16::MAX;
pub const TERMINAL_STACK_CAPACITY: usize = 8;
const MAX_ACTIONS: usize = 6;

#[inline]
fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([b[0], b[1]]))
}

#[inline]
fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
}

#[inline]
fn checked_table_end(
    bytes_len: usize,
    start: usize,
    count: usize,
    stride: usize,
) -> Result<usize, &'static str> {
    let size = count.checked_mul(stride).ok_or("TRM1 table size overflow")?;
    let end = start.checked_add(size).ok_or("TRM1 table offset overflow")?;
    if end > bytes_len {
        return Err("TRM1 table exceeds input buffer");
    }
    Ok(end)
}

#[derive(Clone, Copy)]
pub struct TerminalPack<'a> {
    bytes: &'a [u8],
    terminal_count: usize,
    item_count: usize,
    #[allow(dead_code)]
    condition_count: usize,
    terminal_at: usize,
    item_at: usize,
    condition_at: usize,
    strings_at: usize,
    strings_len: usize,
    scripts_at: usize,
    scripts_len: usize,
}

impl<'a> TerminalPack<'a> {
    /// Parse and validate a complete TRM1 v1 pack. All views borrow `bytes`.
    pub fn parse(bytes: &'a [u8]) -> Result<Self, &'static str> {
        if bytes.len() < HEADER_SIZE {
            return Err("TRM1 header is truncated");
        }
        if bytes.get(0..4) != Some(&b"TRM1"[..]) {
            return Err("invalid TRM1 magic");
        }
        if read_u32(bytes, 4) != Some(1) {
            return Err("unsupported TRM1 version");
        }

        let terminal_count = usize::try_from(read_u32(bytes, 8).ok_or("TRM1 header is truncated")?)
            .map_err(|_| "TRM1 terminal count overflow")?;
        let item_count = usize::try_from(read_u32(bytes, 12).ok_or("TRM1 header is truncated")?)
            .map_err(|_| "TRM1 item count overflow")?;
        let condition_count = usize::try_from(read_u32(bytes, 16).ok_or("TRM1 header is truncated")?)
            .map_err(|_| "TRM1 condition count overflow")?;
        let strings_len = usize::try_from(read_u32(bytes, 20).ok_or("TRM1 header is truncated")?)
            .map_err(|_| "TRM1 string table size overflow")?;
        let scripts_len = usize::try_from(read_u32(bytes, 24).ok_or("TRM1 header is truncated")?)
            .map_err(|_| "TRM1 script blob size overflow")?;

        // The visible-items API reserves u16::MAX for the synthetic Back row.
        if item_count > usize::from(u16::MAX) {
            return Err("TRM1 item table exceeds u16 index capacity");
        }

        let terminal_at = HEADER_SIZE;
        let item_at = checked_table_end(bytes.len(), terminal_at, terminal_count, TERMINAL_ROW_SIZE)?;
        let condition_at = checked_table_end(bytes.len(), item_at, item_count, ITEM_ROW_SIZE)?;
        let strings_at = checked_table_end(bytes.len(), condition_at, condition_count, CONDITION_ROW_SIZE)?;
        let scripts_at = strings_at.checked_add(strings_len).ok_or("TRM1 string table offset overflow")?;
        let end = scripts_at.checked_add(scripts_len).ok_or("TRM1 script blob offset overflow")?;
        if end != bytes.len() {
            return Err("TRM1 payload length does not match header");
        }

        let pack = Self {
            bytes,
            terminal_count,
            item_count,
            condition_count,
            terminal_at,
            item_at,
            condition_at,
            strings_at,
            strings_len,
            scripts_at,
            scripts_len,
        };

        // Terminal rows must be strictly FormID-sorted for binary search. Validate
        // all item ranges and header strings while walking the fixed-size rows.
        let mut previous_form = None;
        for index in 0..terminal_count {
            let row = pack.terminal_row(index);
            let form_id = read_u32(row, 0).ok_or("TRM1 terminal row is truncated")?;
            if let Some(previous) = previous_form {
                if form_id <= previous {
                    return Err("TRM1 terminals are not strictly FormID-sorted");
                }
            }
            previous_form = Some(form_id);
            let header = read_u32(row, 4).ok_or("TRM1 terminal row is truncated")?;
            pack.validate_string(header)?;
            let first_item = usize::try_from(read_u32(row, 20).ok_or("TRM1 terminal row is truncated")?)
                .map_err(|_| "TRM1 item range overflow")?;
            let count = usize::from(read_u16(row, 24).ok_or("TRM1 terminal row is truncated")?);
            let item_end = first_item.checked_add(count).ok_or("TRM1 item range overflow")?;
            if item_end > item_count {
                return Err("TRM1 terminal item range is out of bounds");
            }
        }

        // Every item row is validated, including rows not currently selected.
        for index in 0..item_count {
            let row = pack.item_row(index);
            let text = read_u32(row, 0).ok_or("TRM1 item row is truncated")?;
            let result = read_u32(row, 4).ok_or("TRM1 item row is truncated")?;
            pack.validate_string(text)?;
            pack.validate_string(result)?;

            let first_cond = usize::try_from(read_u32(row, 28).ok_or("TRM1 item row is truncated")?)
                .map_err(|_| "TRM1 condition range overflow")?;
            let cond_count = usize::from(read_u16(row, 32).ok_or("TRM1 item row is truncated")?);
            let cond_end = first_cond.checked_add(cond_count).ok_or("TRM1 condition range overflow")?;
            if cond_end > condition_count {
                return Err("TRM1 item condition range is out of bounds");
            }

            let script_offset = read_u32(row, 20).ok_or("TRM1 item row is truncated")?;
            let script_len = usize::try_from(read_u32(row, 24).ok_or("TRM1 item row is truncated")?)
                .map_err(|_| "TRM1 script length overflow")?;
            if script_len == 0 {
                if script_offset != NONE
                    && usize::try_from(script_offset).map_or(true, |offset| offset > scripts_len)
                {
                    return Err("TRM1 empty script offset is out of bounds");
                }
            } else {
                if script_offset == NONE {
                    return Err("TRM1 script has no offset");
                }
                let offset = usize::try_from(script_offset).map_err(|_| "TRM1 script offset overflow")?;
                if pack.script_at(offset, script_len).is_none() {
                    return Err("TRM1 script payload is malformed or out of bounds");
                }
            }
        }

        Ok(pack)
    }

    pub const fn terminal_count(&self) -> usize {
        self.terminal_count
    }

    pub const fn item_count(&self) -> usize {
        self.item_count
    }

    /// Look up a terminal by FormID using the sorted terminal table.
    pub fn terminal(&self, form_id: u32) -> Option<TerminalView<'a>> {
        let mut low = 0usize;
        let mut high = self.terminal_count;
        while low < high {
            let mid = low + (high - low) / 2;
            let current = read_u32(self.terminal_row(mid), 0)?;
            if current < form_id {
                low = mid + 1;
            } else {
                high = mid;
            }
        }
        if low < self.terminal_count && read_u32(self.terminal_row(low), 0) == Some(form_id) {
            Some(TerminalView { pack: *self, index: low })
        } else {
            None
        }
    }

    fn terminal_row(&self, index: usize) -> &'a [u8] {
        let start = self.terminal_at + index * TERMINAL_ROW_SIZE;
        self.bytes.get(start..start + TERMINAL_ROW_SIZE).unwrap_or(&[])
    }

    fn item_row(&self, index: usize) -> &'a [u8] {
        let start = self.item_at + index * ITEM_ROW_SIZE;
        self.bytes.get(start..start + ITEM_ROW_SIZE).unwrap_or(&[])
    }

    fn condition_row(&self, index: usize) -> Option<&'a [u8; CONDITION_ROW_SIZE]> {
        let start = self.condition_at.checked_add(index.checked_mul(CONDITION_ROW_SIZE)?)?;
        let row = self.bytes.get(start..start.checked_add(CONDITION_ROW_SIZE)?)?;
        <&[u8; CONDITION_ROW_SIZE]>::try_from(row).ok()
    }

    fn validate_string(&self, offset: u32) -> Result<(), &'static str> {
        if offset == NONE {
            return Ok(());
        }
        let offset = usize::try_from(offset).map_err(|_| "TRM1 string offset overflow")?;
        if offset >= self.strings_len {
            return Err("TRM1 string offset is out of bounds");
        }
        let start = self.strings_at + offset;
        let tail = self.bytes.get(start..self.strings_at + self.strings_len)
            .ok_or("TRM1 string table is truncated")?;
        let end = tail.iter().position(|byte| *byte == 0).ok_or("TRM1 string is not NUL-terminated")?;
        std::str::from_utf8(&tail[..end]).map_err(|_| "TRM1 string is not UTF-8")?;
        Ok(())
    }

    fn string(&self, offset: u32) -> Option<&'a str> {
        if offset == NONE {
            return None;
        }
        let offset = usize::try_from(offset).ok()?;
        if offset >= self.strings_len {
            return None;
        }
        let start = self.strings_at.checked_add(offset)?;
        let end_table = self.strings_at.checked_add(self.strings_len)?;
        let tail = self.bytes.get(start..end_table)?;
        let end = tail.iter().position(|byte| *byte == 0)?;
        std::str::from_utf8(&tail[..end]).ok()
    }

    fn script_at(&self, offset: usize, len: usize) -> Option<ScriptBytes<'a>> {
        let start = self.scripts_at.checked_add(offset)?;
        let end = start.checked_add(len)?;
        if end > self.scripts_at.checked_add(self.scripts_len)? {
            return None;
        }
        let data = self.bytes.get(start..end)?;
        let schr_len = usize::try_from(read_u32(data, 0)?).ok()?;
        let schr_start = 4usize;
        let schr_end = schr_start.checked_add(schr_len)?;
        let schr = data.get(schr_start..schr_end)?;
        let scda_len = usize::try_from(read_u32(data, schr_end)?).ok()?;
        let scda_start = schr_end.checked_add(4)?;
        let scda_end = scda_start.checked_add(scda_len)?;
        let scda = data.get(scda_start..scda_end)?;
        let ref_count = usize::try_from(read_u32(data, scda_end)?).ok()?;
        let refs_len = ref_count.checked_mul(4)?;
        let refs_start = scda_end.checked_add(4)?;
        let refs_end = refs_start.checked_add(refs_len)?;
        let refs = data.get(refs_start..refs_end)?;
        if refs_end != data.len() {
            return None;
        }
        Some(ScriptBytes { schr, scda, refs })
    }
}

#[derive(Clone, Copy)]
pub struct TerminalView<'a> {
    pack: TerminalPack<'a>,
    index: usize,
}

impl<'a> TerminalView<'a> {
    fn row(&self) -> &'a [u8] {
        self.pack.terminal_row(self.index)
    }

    pub fn form_id(&self) -> u32 {
        read_u32(self.row(), 0).unwrap_or(0)
    }

    pub fn header(&self) -> Option<&'a str> {
        self.pack.string(read_u32(self.row(), 4)?)
    }

    pub fn difficulty(&self) -> u8 {
        self.row().get(8).copied().unwrap_or(0)
    }

    pub fn flags(&self) -> u8 {
        self.row().get(9).copied().unwrap_or(0)
    }

    pub fn password_note(&self) -> Option<u32> {
        match read_u32(self.row(), 12) {
            Some(0) | Some(NONE) | None => None,
            Some(id) => Some(id),
        }
    }

    pub fn items(&self) -> TerminalItems<'a> {
        let first = read_u32(self.row(), 20).unwrap_or(0) as usize;
        let count = usize::from(read_u16(self.row(), 24).unwrap_or(0));
        TerminalItems { pack: self.pack, next: first, end: first.saturating_add(count) }
    }

    fn item_range(&self) -> (usize, usize) {
        let first = read_u32(self.row(), 20).unwrap_or(0) as usize;
        let count = usize::from(read_u16(self.row(), 24).unwrap_or(0));
        (first, first.saturating_add(count))
    }
}

pub struct TerminalItems<'a> {
    pack: TerminalPack<'a>,
    next: usize,
    end: usize,
}

impl<'a> Iterator for TerminalItems<'a> {
    type Item = ItemView<'a>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.next >= self.end {
            return None;
        }
        let index = self.next;
        self.next += 1;
        Some(ItemView { pack: self.pack, index })
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let remaining = self.end.saturating_sub(self.next);
        (remaining, Some(remaining))
    }
}

impl ExactSizeIterator for TerminalItems<'_> {}

#[derive(Clone, Copy)]
pub struct ItemView<'a> {
    pack: TerminalPack<'a>,
    index: usize,
}

impl<'a> ItemView<'a> {
    fn row(&self) -> &'a [u8] {
        self.pack.item_row(self.index)
    }

    /// Global item-table index, matching the values returned by `visible_items`.
    pub fn index(&self) -> u16 {
        u16::try_from(self.index).unwrap_or(TERMINAL_BACK_ITEM)
    }

    pub fn text(&self) -> Option<&'a str> {
        self.pack.string(read_u32(self.row(), 0)?)
    }

    pub fn result_text(&self) -> Option<&'a str> {
        self.pack.string(read_u32(self.row(), 4)?)
    }

    pub fn flags(&self) -> u8 {
        self.row().get(8).copied().unwrap_or(0)
    }

    pub fn display_note(&self) -> Option<u32> {
        match read_u32(self.row(), 12) {
            Some(0) | Some(NONE) | None => None,
            Some(id) => Some(id),
        }
    }

    pub fn submenu(&self) -> Option<u32> {
        match read_u32(self.row(), 16) {
            Some(0) | Some(NONE) | None => None,
            Some(id) => Some(id),
        }
    }

    pub fn script(&self) -> Option<ScriptBytes<'a>> {
        let offset = read_u32(self.row(), 20)?;
        let len = usize::try_from(read_u32(self.row(), 24)?).ok()?;
        if len == 0 || offset == NONE {
            return None;
        }
        self.pack.script_at(usize::try_from(offset).ok()?, len)
    }

    pub fn conditions(&self) -> impl Iterator<Item = &'a [u8; CONDITION_ROW_SIZE]> + 'a {
        let first = read_u32(self.row(), 28).unwrap_or(0) as usize;
        let count = usize::from(read_u16(self.row(), 32).unwrap_or(0));
        let pack = self.pack;
        (first..first.saturating_add(count)).filter_map(move |index| pack.condition_row(index))
    }
}

#[derive(Clone, Copy)]
pub struct ScriptBytes<'a> {
    pub schr: &'a [u8],
    pub scda: &'a [u8],
    /// Little-endian u32 reference IDs, in the order written by the baker.
    pub refs: &'a [u8],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalAction<'a> {
    MarkVisited { item_index: u16 },
    RunScript { item_index: u16 },
    ShowText(&'a str),
    AddNote(u32),
    DisplayNote(u32),
    /// Mirrors the native ComputersMenu note-shown global after note handling.
    SetNoteShown(bool),
    Submenu(u32),
    ForceRedraw,
    Back,
    Close,
    StackFull,
}

/// Up to six native-order effects for one selected menu item.
#[derive(Clone, Copy)]
pub struct TerminalActions<'a> {
    actions: [Option<TerminalAction<'a>>; MAX_ACTIONS],
    len: usize,
}

impl<'a> TerminalActions<'a> {
    fn new() -> Self {
        Self { actions: [None; MAX_ACTIONS], len: 0 }
    }

    fn push(&mut self, action: TerminalAction<'a>) {
        if let Some(slot) = self.actions.get_mut(self.len) {
            *slot = Some(action);
            self.len += 1;
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn get(&self, index: usize) -> Option<TerminalAction<'a>> {
        self.actions.get(index).copied().flatten()
    }

    pub fn iter(&self) -> impl Iterator<Item = TerminalAction<'a>> + '_ {
        self.actions[..self.len].iter().filter_map(|action| *action)
    }
}

/// Native menu-item flags at TERMINAL_MENU_ITEM + 0x74.
pub const ITEM_FLAG_ADD_NOTE: u8 = 0x01;
pub const ITEM_FLAG_FORCE_REDRAW: u8 = 0x02;
pub const ITEM_FLAG_VISITED: u8 = 0x04;
/// The task's terminal-condition convention: low bit of CTDA byte 0 joins this row
/// to the following row with OR; the resulting groups are combined with AND.
pub const TERMINAL_CTDA_FLAG_OR: u8 = 0x01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TerminalSession {
    current: u32,
    stack: [u32; TERMINAL_STACK_CAPACITY],
    depth: usize,
}

impl TerminalSession {
    pub const fn open(root_form: u32) -> Self {
        Self { current: root_form, stack: [0; TERMINAL_STACK_CAPACITY], depth: 0 }
    }

    pub const fn current(&self) -> u32 {
        self.current
    }

    /// Writes visible global item-table indices, then the synthetic Back row in a
    /// submenu. Conditions within an item use OR groups joined by AND.
    pub fn visible_items(
        &self,
        pack: &TerminalPack<'_>,
        eval: &mut dyn FnMut(&[u8; CONDITION_ROW_SIZE]) -> bool,
        out: &mut [u16; 32],
    ) -> usize {
        let Some(terminal) = pack.terminal(self.current) else { return 0 };
        let mut written = 0usize;
        for item in terminal.items() {
            if written == out.len() {
                break;
            }
            if item_conditions_pass(&item, eval) {
                out[written] = item.index();
                written += 1;
            }
        }
        if self.depth != 0 && written < out.len() {
            out[written] = TERMINAL_BACK_ITEM;
            written += 1;
        }
        written
    }

    /// Selects a global item-table index from `visible_items`. Passing
    /// `TERMINAL_BACK_ITEM` selects the native synthetic Back row.
    pub fn select<'a>(
        &mut self,
        pack: &TerminalPack<'a>,
        item_index: u16,
    ) -> TerminalActions<'a> {
        let mut actions = TerminalActions::new();
        if item_index == TERMINAL_BACK_ITEM {
            actions.push(if self.back() { TerminalAction::Back } else { TerminalAction::Close });
            return actions;
        }

        let Some(terminal) = pack.terminal(self.current) else { return actions };
        let (first, end) = terminal.item_range();
        let index = usize::from(item_index);
        if index < first || index >= end {
            return actions;
        }
        let Some(item) = pack.item(index) else { return actions };
        let flags = item.flags();

        // ComputersMenu click order: set the native visited bit, run result
        // script, then either push the submenu or present text and note effects.
        actions.push(TerminalAction::MarkVisited { item_index });
        if item.script().is_some() {
            actions.push(TerminalAction::RunScript { item_index });
        }
        if let Some(submenu) = item.submenu() {
            if self.depth < TERMINAL_STACK_CAPACITY {
                self.stack[self.depth] = self.current;
                self.depth += 1;
                self.current = submenu;
                actions.push(TerminalAction::Submenu(submenu));
                actions.push(TerminalAction::SetNoteShown(false));
            } else {
                actions.push(TerminalAction::StackFull);
                actions.push(TerminalAction::SetNoteShown(false));
            }
            return actions;
        }

        if let Some(text) = item.result_text() {
            actions.push(TerminalAction::ShowText(text));
        }
        if let Some(note) = item.display_note() {
            if flags & ITEM_FLAG_ADD_NOTE != 0 {
                // The action executor should add only if the player does not
                // already own this note, matching PlayerCharacter::HasNote.
                actions.push(TerminalAction::AddNote(note));
            }
            actions.push(TerminalAction::DisplayNote(note));
            actions.push(TerminalAction::SetNoteShown(flags & ITEM_FLAG_FORCE_REDRAW != 0));
        } else {
            if flags & ITEM_FLAG_FORCE_REDRAW != 0 {
                actions.push(TerminalAction::ForceRedraw);
            }
            actions.push(TerminalAction::SetNoteShown(false));
        }
        actions
    }

    /// Pop one submenu. Returns false at the root, which means close the menu.
    pub fn back(&mut self) -> bool {
        if self.depth == 0 {
            return false;
        }
        self.depth -= 1;
        self.current = self.stack[self.depth];
        self.stack[self.depth] = 0;
        true
    }
}

impl<'a> TerminalPack<'a> {
    /// Borrow an item by its global row index (the index carried by RunScript).
    pub fn item(&self, index: usize) -> Option<ItemView<'a>> {
        (index < self.item_count).then_some(ItemView { pack: *self, index })
    }
}

fn item_conditions_pass(item: &ItemView<'_>, eval: &mut dyn FnMut(&[u8; CONDITION_ROW_SIZE]) -> bool) -> bool {
    let mut in_or_group = false;
    let mut group_or = false;
    for condition in item.conditions() {
        let passes = eval(condition);
        let has_or = condition[0] & TERMINAL_CTDA_FLAG_OR != 0;
        if has_or {
            group_or = if in_or_group { group_or || passes } else { passes };
            in_or_group = true;
        } else if in_or_group {
            let group_passes = group_or || passes;
            group_or = false;
            in_or_group = false;
            if !group_passes {
                return false;
            }
        } else if !passes {
            return false;
        }
    }
    !in_or_group || group_or
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u16(out: &mut [u8], at: usize, value: u16) {
        out[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn put_u32(out: &mut [u8], at: usize, value: u32) {
        out[at..at + 4].copy_from_slice(&value.to_le_bytes());
    }

    fn push_u32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn add_string(table: &mut Vec<u8>, value: &str) -> u32 {
        let offset = table.len() as u32;
        table.extend_from_slice(value.as_bytes());
        table.push(0);
        offset
    }

    fn condition(or_next: bool, marker: u8) -> [u8; CONDITION_ROW_SIZE] {
        let mut row = [0u8; CONDITION_ROW_SIZE];
        row[0] = if or_next { TERMINAL_CTDA_FLAG_OR } else { 0 };
        row[1] = marker;
        row
    }

    /// Two terminals, three items, three CTDAs, a populated string table and a
    /// complete SCHR/SCDA/reference script blob (not a minimal empty fixture).
    fn realistic_pack() -> Vec<u8> {
        let mut strings = Vec::new();
        let root_header = add_string(&mut strings, "Root terminal header");
        let sub_header = add_string(&mut strings, "Submenu header");
        let encrypted = add_string(&mut strings, "Read encrypted file");
        let result = add_string(&mut strings, "Access granted");
        let sub_item = add_string(&mut strings, "Open lower directory");
        let nested_item = add_string(&mut strings, "Nested entry");
        let nested_result = add_string(&mut strings, "Nested result");

        let mut script = Vec::new();
        push_u32(&mut script, 2);
        script.extend_from_slice(&[0x11, 0x22]); // SCHR
        push_u32(&mut script, 3);
        script.extend_from_slice(&[0xaa, 0xbb, 0xcc]); // SCDA
        push_u32(&mut script, 1);
        push_u32(&mut script, 0x1234_5678); // refs

        let terminal_at = HEADER_SIZE;
        let item_at = terminal_at + 2 * TERMINAL_ROW_SIZE;
        let condition_at = item_at + 3 * ITEM_ROW_SIZE;
        let strings_at = condition_at + 3 * CONDITION_ROW_SIZE;
        let scripts_at = strings_at + strings.len();
        let mut bytes = vec![0u8; scripts_at];
        bytes.extend_from_slice(&script);

        bytes[0..4].copy_from_slice(b"TRM1");
        put_u32(&mut bytes, 4, 1);
        put_u32(&mut bytes, 8, 2);
        put_u32(&mut bytes, 12, 3);
        put_u32(&mut bytes, 16, 3);
        put_u32(&mut bytes, 20, strings.len() as u32);
        put_u32(&mut bytes, 24, script.len() as u32);

        // Root terminal row.
        put_u32(&mut bytes, terminal_at, 0x10);
        put_u32(&mut bytes, terminal_at + 4, root_header);
        bytes[terminal_at + 8] = 2;
        bytes[terminal_at + 9] = 4;
        bytes[terminal_at + 10] = 1;
        put_u32(&mut bytes, terminal_at + 12, 0x500);
        put_u32(&mut bytes, terminal_at + 16, 0x600);
        put_u32(&mut bytes, terminal_at + 20, 0);
        put_u16(&mut bytes, terminal_at + 24, 2);

        // Submenu terminal row.
        let sub = terminal_at + TERMINAL_ROW_SIZE;
        put_u32(&mut bytes, sub, 0x20);
        put_u32(&mut bytes, sub + 4, sub_header);
        bytes[sub + 8] = 0;
        bytes[sub + 9] = 0;
        bytes[sub + 10] = 2;
        put_u32(&mut bytes, sub + 12, 0);
        put_u32(&mut bytes, sub + 16, 0);
        put_u32(&mut bytes, sub + 20, 2);
        put_u16(&mut bytes, sub + 24, 1);

        // Root item 0: conditional, scripted, result text, note + Add Note.
        put_u32(&mut bytes, item_at, encrypted);
        put_u32(&mut bytes, item_at + 4, result);
        bytes[item_at + 8] = ITEM_FLAG_ADD_NOTE | ITEM_FLAG_FORCE_REDRAW;
        put_u32(&mut bytes, item_at + 12, 0x300);
        put_u32(&mut bytes, item_at + 16, 0);
        put_u32(&mut bytes, item_at + 20, 0);
        put_u32(&mut bytes, item_at + 24, script.len() as u32);
        put_u32(&mut bytes, item_at + 28, 0);
        put_u16(&mut bytes, item_at + 32, 3);

        // Root item 1: submenu push target; no script or note.
        let sub_item_at = item_at + ITEM_ROW_SIZE;
        put_u32(&mut bytes, sub_item_at, sub_item);
        put_u32(&mut bytes, sub_item_at + 4, NONE);
        put_u32(&mut bytes, sub_item_at + 16, 0x20);
        put_u32(&mut bytes, sub_item_at + 20, NONE);
        put_u32(&mut bytes, sub_item_at + 24, 0);
        put_u32(&mut bytes, sub_item_at + 28, 3);
        put_u16(&mut bytes, sub_item_at + 32, 0);

        // Submenu item 2: Force Redraw without a display note.
        let nested = item_at + 2 * ITEM_ROW_SIZE;
        put_u32(&mut bytes, nested, nested_item);
        put_u32(&mut bytes, nested + 4, nested_result);
        bytes[nested + 8] = ITEM_FLAG_FORCE_REDRAW;
        put_u32(&mut bytes, nested + 12, 0);
        put_u32(&mut bytes, nested + 16, 0);
        put_u32(&mut bytes, nested + 20, NONE);
        put_u32(&mut bytes, nested + 24, 0);
        put_u32(&mut bytes, nested + 28, 3);
        put_u16(&mut bytes, nested + 32, 0);

        let conds = [condition(true, 10), condition(false, 11), condition(false, 12)];
        for (index, row) in conds.iter().enumerate() {
            let at = condition_at + index * CONDITION_ROW_SIZE;
            bytes[at..at + CONDITION_ROW_SIZE].copy_from_slice(row);
        }
        bytes[strings_at..strings_at + strings.len()].copy_from_slice(&strings);
        bytes
    }

    #[test]
    fn parses_sorted_terminals_strings_and_nested_script_slices() {
        let bytes = realistic_pack();
        let pack = TerminalPack::parse(&bytes).expect("valid hand-built TRM1");
        assert_eq!(pack.terminal_count(), 2);
        assert_eq!(pack.item_count(), 3);
        assert!(pack.terminal(0x99).is_none());

        let root = pack.terminal(0x10).unwrap();
        assert_eq!(root.header(), Some("Root terminal header"));
        assert_eq!(root.difficulty(), 2);
        assert_eq!(root.flags(), 4);
        assert_eq!(root.password_note(), Some(0x500));
        let mut items = root.items();
        let item = items.next().unwrap();
        assert_eq!(item.text(), Some("Read encrypted file"));
        assert_eq!(item.result_text(), Some("Access granted"));
        let script = item.script().unwrap();
        assert_eq!(script.schr, &[0x11, 0x22]);
        assert_eq!(script.scda, &[0xaa, 0xbb, 0xcc]);
        assert_eq!(script.refs, &0x1234_5678u32.to_le_bytes());
        assert_eq!(items.len(), 1);
    }

    #[test]
    fn conditions_hide_items_and_or_rows_join_before_and() {
        let bytes = realistic_pack();
        let pack = TerminalPack::parse(&bytes).unwrap();
        let session = TerminalSession::open(0x10);
        let mut out = [0u16; 32];

        let mut never = |_row: &[u8; CONDITION_ROW_SIZE]| false;
        assert_eq!(session.visible_items(&pack, &mut never, &mut out), 1);
        assert_eq!(out[0], 1); // item 0 hidden; unconditional submenu remains

        let mut only_second_passes = |row: &[u8; CONDITION_ROW_SIZE]| row[1] == 11;
        assert_eq!(session.visible_items(&pack, &mut only_second_passes, &mut out), 1);
        assert_eq!(out[0], 1); // (false OR true) AND false still fails

        let mut second_and_third_pass = |row: &[u8; CONDITION_ROW_SIZE]| row[1] != 10;
        assert_eq!(session.visible_items(&pack, &mut second_and_third_pass, &mut out), 2);
        assert_eq!(&out[..2], &[0, 1]); // (false OR true) AND true passes
    }

    #[test]
    fn select_returns_native_effect_order_and_submenu_back_works() {
        let bytes = realistic_pack();
        let pack = TerminalPack::parse(&bytes).unwrap();
        let mut session = TerminalSession::open(0x10);

        let actions = session.select(&pack, 0);
        assert_eq!(actions.len(), 6);
        assert_eq!(actions.get(0), Some(TerminalAction::MarkVisited { item_index: 0 }));
        assert_eq!(actions.get(1), Some(TerminalAction::RunScript { item_index: 0 }));
        assert_eq!(actions.get(2), Some(TerminalAction::ShowText("Access granted")));
        assert_eq!(actions.get(3), Some(TerminalAction::AddNote(0x300)));
        assert_eq!(actions.get(4), Some(TerminalAction::DisplayNote(0x300)));
        assert_eq!(actions.get(5), Some(TerminalAction::SetNoteShown(true)));

        let submenu = session.select(&pack, 1);
        assert_eq!(submenu.get(0), Some(TerminalAction::MarkVisited { item_index: 1 }));
        assert_eq!(submenu.get(1), Some(TerminalAction::Submenu(0x20)));
        assert_eq!(submenu.get(2), Some(TerminalAction::SetNoteShown(false)));
        assert_eq!(session.current(), 0x20);

        let mut out = [0u16; 32];
        let mut all = |_row: &[u8; CONDITION_ROW_SIZE]| true;
        let count = session.visible_items(&pack, &mut all, &mut out);
        assert_eq!(&out[..count], &[2, TERMINAL_BACK_ITEM]);
        let nested = session.select(&pack, 2);
        assert_eq!(nested.get(0), Some(TerminalAction::MarkVisited { item_index: 2 }));
        assert_eq!(nested.get(1), Some(TerminalAction::ShowText("Nested result")));
        assert_eq!(nested.get(2), Some(TerminalAction::ForceRedraw));
        assert_eq!(nested.get(3), Some(TerminalAction::SetNoteShown(false)));
        assert_eq!(session.select(&pack, TERMINAL_BACK_ITEM).get(0), Some(TerminalAction::Back));
        assert_eq!(session.current(), 0x10);
        assert!(!session.back()); // root means close
    }

    #[test]
    fn rejects_bad_tables_offsets_scripts_and_trailing_bytes() {
        let mut bytes = realistic_pack();
        put_u32(&mut bytes, 8, u32::MAX);
        assert!(TerminalPack::parse(&bytes).is_err());

        let mut bytes = realistic_pack();
        let item_at = HEADER_SIZE + 2 * TERMINAL_ROW_SIZE;
        put_u32(&mut bytes, item_at + 28, u32::MAX);
        assert!(TerminalPack::parse(&bytes).is_err());

        let mut bytes = realistic_pack();
        let item_at = HEADER_SIZE + 2 * TERMINAL_ROW_SIZE;
        put_u32(&mut bytes, item_at + 24, u32::MAX);
        assert!(TerminalPack::parse(&bytes).is_err());

        let mut bytes = realistic_pack();
        bytes.push(0);
        assert!(TerminalPack::parse(&bytes).is_err());
    }
}
