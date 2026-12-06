//! The indexing pass: one sequential read per plugin, skipping temporary and distant cell
//! children by their group size.

use crate::{Cell, Loc, Plugin, RecordKind, Span};
use fnv_esm::raw::{group_type, record_flags, GroupHeader, RecordHeader, GRUP, RECORD_HEADER_SIZE};
use std::collections::HashMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Mutex;

/// Default read size of the indexing pass. Smaller chunks read fewer bytes of the skipped
/// groups but issue more reads; see `Store::open_with_chunk`.
pub const DEFAULT_READ_CHUNK: usize = 256 << 10;

#[derive(Clone, Debug, Default)]
pub struct ScanStats {
    pub records_seen: u64,
    pub persistent_refs: u64,
    pub groups_skipped: u64,
    /// Bytes of temporary/distant children never read.
    pub bytes_skipped: u64,
    /// Bytes actually read from the plugins.
    pub bytes_read: u64,
    /// Read calls issued.
    pub reads: u64,
}

fn bad(msg: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.into())
}

pub fn parse_record_header(b: &[u8]) -> io::Result<RecordHeader> {
    if b.len() < RECORD_HEADER_SIZE {
        return Err(bad("record header truncated"));
    }
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u16_at = |i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap());
    Ok(RecordHeader {
        sig: b[0..4].try_into().unwrap(),
        data_size: u32_at(4),
        flags: u32_at(8),
        form_id: u32_at(12),
        vc_info: u32_at(16),
        form_version: u16_at(20),
        vc_info2: u16_at(22),
    })
}

pub fn parse_group_header(b: &[u8]) -> io::Result<GroupHeader> {
    if b.len() < 24 || b[0..4] != GRUP {
        return Err(bad("group header expected"));
    }
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let u16_at = |i: usize| u16::from_le_bytes(b[i..i + 2].try_into().unwrap());
    Ok(GroupHeader {
        size: u32_at(4),
        label: b[8..12].try_into().unwrap(),
        group_type: u32_at(12) as i32,
        stamp: u16_at(16),
        unknown1: u16_at(18),
        version: u16_at(20),
        unknown2: u16_at(22),
    })
}

/// Calls `f(record bytes, absolute offset)` for every record inside a group held in `buf`
/// (which starts with the group header), descending into nested groups.
pub fn visit_group_records(
    buf: &[u8],
    base_offset: u32,
    f: &mut dyn FnMut(&[u8], u32) -> io::Result<()>,
) -> io::Result<()> {
    let gh = parse_group_header(buf)?;
    let end = (gh.size as usize).min(buf.len());
    let mut p = 24;
    while p + 24 <= end {
        if buf[p..p + 4] == GRUP {
            let inner = parse_group_header(&buf[p..])?;
            let size = inner.size as usize;
            if size < 24 || p + size > end {
                return Err(bad(format!("nested group at +{p} overruns its parent")));
            }
            visit_group_records(&buf[p..p + size], base_offset + p as u32, f)?;
            p += size;
        } else {
            let rh = parse_record_header(&buf[p..])?;
            let size = RECORD_HEADER_SIZE + rh.data_size as usize;
            if p + size > end {
                return Err(bad(format!("record at +{p} overruns its group")));
            }
            f(&buf[p..p + size], base_offset + p as u32)?;
            p += size;
        }
    }
    Ok(())
}

/// Sequential reader with one large buffer; skipping forward costs nothing until the next read.
struct SeqReader {
    file: File,
    chunk: usize,
    buf: Vec<u8>,
    buf_start: u64,
    file_size: u64,
    bytes_read: u64,
    reads: u64,
}

impl SeqReader {
    fn bytes(&mut self, pos: u64, n: usize) -> io::Result<&[u8]> {
        let in_buf = pos >= self.buf_start && pos + n as u64 <= self.buf_start + self.buf.len() as u64;
        if !in_buf {
            if pos + n as u64 > self.file_size {
                return Err(bad(format!("read past the end of the file at {pos}")));
            }
            let want = n.max(self.chunk).min((self.file_size - pos) as usize);
            self.buf.resize(want, 0);
            self.file.seek(SeekFrom::Start(pos))?;
            self.file.read_exact(&mut self.buf)?;
            self.buf_start = pos;
            self.bytes_read += want as u64;
            self.reads += 1;
        }
        let at = (pos - self.buf_start) as usize;
        Ok(&self.buf[at..at + n])
    }
}

#[derive(Default)]
pub struct Builder {
    records: Vec<Loc>,
    cells: Vec<Cell>,
    cell_by_id: HashMap<u32, u32>,
    children: Vec<(u32, Span)>,
    stats: ScanStats,
}

struct Ctx<'a> {
    plugin: &'a Plugin,
    world: u32,
    /// Inside an exterior cell block. A worldspace's CELL outside the blocks is its persistent
    /// cell, which holds the persistent references of the whole worldspace (doors with
    /// teleports among them) whatever grid cell they stand in; FalloutNV.esm's WastelandNV one
    /// stores XCLC (0, 0) [observed], so the grid must not come from XCLC there.
    in_block: bool,
}

pub fn scan_plugin(path: &Path, name: &str, index: u8, load_order: &[String], chunk: usize, b: &mut Builder) -> io::Result<Plugin> {
    let file = File::open(path)?;
    let file_size = file.metadata()?.len();
    if file_size > u64::from(u32::MAX) {
        return Err(bad(format!("{name}: larger than 4 GiB")));
    }
    let mut r = SeqReader { file, chunk, buf: Vec::new(), buf_start: 0, file_size, bytes_read: 0, reads: 0 };

    // TES4 header: masters, mapped to load-order indices.
    let rh = parse_record_header(r.bytes(0, RECORD_HEADER_SIZE)?)?;
    if &rh.sig != b"TES4" {
        return Err(bad(format!("{name}: not a plugin (no TES4 header)")));
    }
    let header_len = RECORD_HEADER_SIZE + rh.data_size as usize;
    let mut masters = Vec::new();
    fnv_esm::raw::visit_subrecords(&r.bytes(0, header_len)?[RECORD_HEADER_SIZE..], |sig, data| {
        if sig == b"MAST" {
            masters.push(data.split(|&c| c == 0).next().unwrap_or(&[]).iter().map(|&c| c as char).collect::<String>());
        }
    })
    .map_err(|(at, msg)| bad(format!("{name}: TES4 subrecord at {at}: {msg}")))?;
    let mut remap = Vec::with_capacity(masters.len() + 1);
    for m in &masters {
        let lo = load_order
            .iter()
            .position(|p| p.eq_ignore_ascii_case(m))
            .ok_or_else(|| bad(format!("{name}: master {m} is not in the load order")))?;
        if lo >= index as usize {
            return Err(bad(format!("{name}: master {m} must load before it")));
        }
        remap.push(lo as u8);
    }
    remap.push(index);

    let plugin = Plugin {
        name: name.to_string(),
        masters,
        remap,
        file_size,
        file: Mutex::new(File::open(path)?), // second handle for random reads after the scan
    };

    let mut pos = header_len as u64;
    {
        let ctx = Ctx { plugin: &plugin, world: 0, in_block: false };
        while pos < file_size {
            let gh = parse_group_header(r.bytes(pos, 24)?)?;
            if gh.size < 24 || pos + u64::from(gh.size) > file_size {
                return Err(bad(format!("{name}: top group at {pos} has a bad size")));
            }
            walk_group(&mut r, pos, &gh, &ctx, b)?;
            pos += u64::from(gh.size);
        }
    }
    b.stats.bytes_read += r.bytes_read;
    b.stats.reads += r.reads;
    Ok(plugin)
}

fn walk_group(r: &mut SeqReader, pos: u64, gh: &GroupHeader, ctx: &Ctx<'_>, b: &mut Builder) -> io::Result<()> {
    match gh.group_type {
        group_type::CELL_TEMPORARY_CHILDREN | group_type::CELL_VISIBLE_DISTANT_CHILDREN => {
            b.stats.groups_skipped += 1;
            b.stats.bytes_skipped += u64::from(gh.size);
            return Ok(());
        }
        group_type::CELL_CHILDREN => {
            let cell = ctx.plugin.remap_form(gh.label_u32());
            b.children.push((cell, Span { plugin: ctx.plugin.load_index(), offset: pos as u32, size: gh.size }));
        }
        _ => {}
    }
    let inner_ctx;
    let ctx = if gh.group_type == group_type::WORLD_CHILDREN {
        inner_ctx = Ctx { plugin: ctx.plugin, world: ctx.plugin.remap_form(gh.label_u32()), in_block: false };
        &inner_ctx
    } else if gh.group_type == group_type::EXTERIOR_CELL_BLOCK || gh.group_type == group_type::EXTERIOR_CELL_SUBBLOCK {
        inner_ctx = Ctx { plugin: ctx.plugin, world: ctx.world, in_block: true };
        &inner_ctx
    } else {
        ctx
    };
    let persistent = gh.group_type == group_type::CELL_PERSISTENT_CHILDREN;

    let end = pos + u64::from(gh.size);
    let mut p = pos + 24;
    while p < end {
        let head = r.bytes(p, 24)?;
        if head[0..4] == GRUP {
            let inner = parse_group_header(head)?;
            if inner.size < 24 || p + u64::from(inner.size) > end {
                return Err(bad(format!("{}: group at {p} overruns its parent", ctx.plugin.name)));
            }
            walk_group(r, p, &inner, ctx, b)?;
            p += u64::from(inner.size);
        } else {
            let rh = parse_record_header(head)?;
            let size = RECORD_HEADER_SIZE as u64 + u64::from(rh.data_size);
            if p + size > end {
                return Err(bad(format!("{}: record at {p} overruns its group", ctx.plugin.name)));
            }
            index_record(r, p, &rh, ctx, persistent, b)?;
            p += size;
        }
    }
    Ok(())
}

fn index_record(r: &mut SeqReader, p: u64, rh: &RecordHeader, ctx: &Ctx<'_>, persistent: bool, b: &mut Builder) -> io::Result<()> {
    b.stats.records_seen += 1;
    let loc = Loc {
        form_id: ctx.plugin.remap_form(rh.form_id),
        sig: rh.sig,
        offset: p as u32,
        data_size: rh.data_size,
        plugin: ctx.plugin.load_index(),
        kind: if persistent { RecordKind::PersistentRef } else { RecordKind::Form },
        compressed: rh.flags & record_flags::COMPRESSED != 0,
        deleted: rh.flags & record_flags::DELETED != 0,
    };
    if persistent {
        b.stats.persistent_refs += 1;
    }
    if &rh.sig == b"CELL" {
        let bytes = r.bytes(p, RECORD_HEADER_SIZE + rh.data_size as usize)?;
        let data = crate::decode_record(bytes, p as u32, loc.plugin)?;
        let mut grid = None;
        let mut flags = 0u8;
        data.visit(|sig, d| {
            if sig == b"XCLC" && d.len() >= 8 {
                grid = Some((i32::from_le_bytes(d[0..4].try_into().unwrap()), i32::from_le_bytes(d[4..8].try_into().unwrap())));
            } else if sig == b"DATA" && !d.is_empty() {
                flags = d[0];
            }
        })?;
        let world = if flags & 1 != 0 { 0 } else { ctx.world };
        let grid = if world == 0 || !ctx.in_block { None } else { grid };
        match b.cell_by_id.get(&loc.form_id) {
            Some(&i) => {
                let c = &mut b.cells[i as usize];
                c.record = loc;
                c.world = world;
                c.grid = grid;
                c.data_flags = flags;
            }
            None => {
                b.cell_by_id.insert(loc.form_id, b.cells.len() as u32);
                b.cells.push(Cell { form_id: loc.form_id, world, grid, data_flags: flags, record: loc, children: Vec::new() });
            }
        }
    }
    b.records.push(loc);
    Ok(())
}

impl Builder {
    pub fn finish(mut self, plugins: Vec<Plugin>, cache_budget: usize) -> crate::Store {
        // One entry per FormID: records were pushed in load order and the sort is stable,
        // so the last of each run is the winner.
        self.records.sort_by_key(|l| l.form_id);
        let mut winners: Vec<Loc> = Vec::with_capacity(self.records.len());
        for loc in self.records {
            match winners.last_mut() {
                Some(last) if last.form_id == loc.form_id => *last = loc,
                _ => winners.push(loc),
            }
        }

        for (cell, span) in self.children {
            if let Some(&i) = self.cell_by_id.get(&cell) {
                self.cells[i as usize].children.push(span);
            }
        }
        crate::Store::from_parts(plugins, winners, self.cells, cache_budget, self.stats)
    }
}
