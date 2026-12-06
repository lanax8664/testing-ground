//! The index saved to a file after the first scan, so later boots skip reading ~300 MB of
//! plugins. It is used only when every plugin of the load order has the same name, size and
//! modification time as when it was written.

use crate::{scan::ScanStats, Cell, Loc, Plugin, RecordKind, Span, Store};
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::Path;
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

const MAGIC: &[u8; 8] = b"NVVIDX02";

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

/// (size, modification seconds or 0 where the platform has none)
pub fn fingerprint(path: &Path) -> io::Result<(u64, u64)> {
    let m = std::fs::metadata(path)?;
    let mtime = m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
    Ok((m.len(), mtime))
}

struct W<T: Write>(T);
impl<T: Write> W<T> {
    fn u8(&mut self, v: u8) -> io::Result<()> {
        self.0.write_all(&[v])
    }
    fn u32(&mut self, v: u32) -> io::Result<()> {
        self.0.write_all(&v.to_le_bytes())
    }
    fn u64(&mut self, v: u64) -> io::Result<()> {
        self.0.write_all(&v.to_le_bytes())
    }
    fn i32(&mut self, v: i32) -> io::Result<()> {
        self.0.write_all(&v.to_le_bytes())
    }
    fn str(&mut self, s: &str) -> io::Result<()> {
        self.u32(s.len() as u32)?;
        self.0.write_all(s.as_bytes())
    }
    fn loc(&mut self, l: &Loc) -> io::Result<()> {
        self.u32(l.form_id)?;
        self.0.write_all(&l.sig)?;
        self.u32(l.offset)?;
        self.u32(l.data_size)?;
        self.0.write_all(&[l.plugin, l.kind as u8, l.compressed as u8, l.deleted as u8])
    }
}

struct R<T: Read>(T);
impl<T: Read> R<T> {
    fn bytes<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut b = [0u8; N];
        self.0.read_exact(&mut b)?;
        Ok(b)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.bytes::<1>()?[0])
    }
    fn u32(&mut self) -> io::Result<u32> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
    fn u64(&mut self) -> io::Result<u64> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }
    fn i32(&mut self) -> io::Result<i32> {
        Ok(i32::from_le_bytes(self.bytes()?))
    }
    fn str(&mut self) -> io::Result<String> {
        let n = self.u32()? as usize;
        if n > 4096 {
            return Err(bad("string too long"));
        }
        let mut b = vec![0u8; n];
        self.0.read_exact(&mut b)?;
        String::from_utf8(b).map_err(|_| bad("string not UTF-8"))
    }
    fn loc(&mut self) -> io::Result<Loc> {
        let form_id = self.u32()?;
        let sig = self.bytes::<4>()?;
        let offset = self.u32()?;
        let data_size = self.u32()?;
        let [plugin, kind, compressed, deleted] = self.bytes::<4>()?;
        Ok(Loc {
            form_id,
            sig,
            offset,
            data_size,
            plugin,
            kind: if kind == 1 { RecordKind::PersistentRef } else { RecordKind::Form },
            compressed: compressed != 0,
            deleted: deleted != 0,
        })
    }
}

pub fn save(store: &Store, data_dir: &Path, path: &Path) -> io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut w = W(BufWriter::with_capacity(256 << 10, File::create(&tmp)?));
        w.0.write_all(MAGIC)?;
        w.u32(store.plugins.len() as u32)?;
        for p in &store.plugins {
            let (size, mtime) = fingerprint(&data_dir.join(&p.name))?;
            w.str(&p.name)?;
            w.u64(size)?;
            w.u64(mtime)?;
            w.u32(p.masters.len() as u32)?;
            for m in &p.masters {
                w.str(m)?;
            }
            w.u32(p.remap.len() as u32)?;
            w.0.write_all(&p.remap)?;
        }
        w.u32(store.records.len() as u32)?;
        for l in &store.records {
            w.loc(l)?;
        }
        w.u32(store.cells.len() as u32)?;
        for c in &store.cells {
            w.u32(c.form_id)?;
            w.u32(c.world)?;
            match c.grid {
                Some((x, y)) => {
                    w.u8(1)?;
                    w.i32(x)?;
                    w.i32(y)?;
                }
                None => w.u8(0)?,
            }
            w.u8(c.data_flags)?;
            w.loc(&c.record)?;
            w.u32(c.children.len() as u32)?;
            for s in &c.children {
                w.u8(s.plugin)?;
                w.u32(s.offset)?;
                w.u32(s.size)?;
            }
        }
        w.0.flush()?;
    }
    std::fs::rename(&tmp, path)
}

/// Loads the saved index when it matches the load order on disk; Ok(None) when it does not.
pub fn load(data_dir: &Path, plugins: &[&str], path: &Path, cache_budget: usize) -> io::Result<Option<Store>> {
    let Ok(file) = File::open(path) else { return Ok(None) };
    let mut r = R(BufReader::with_capacity(256 << 10, file));
    if &r.bytes::<8>()? != MAGIC {
        return Ok(None);
    }
    let count = r.u32()? as usize;
    if count != plugins.len() {
        return Ok(None);
    }
    let mut opened = Vec::with_capacity(count);
    for expected in plugins {
        let name = r.str()?;
        let size = r.u64()?;
        let mtime = r.u64()?;
        if !name.eq_ignore_ascii_case(expected) {
            return Ok(None);
        }
        let full = data_dir.join(&name);
        let Ok((now_size, now_mtime)) = fingerprint(&full) else { return Ok(None) };
        if now_size != size || now_mtime != mtime {
            return Ok(None);
        }
        let n_masters = r.u32()? as usize;
        let mut masters = Vec::with_capacity(n_masters);
        for _ in 0..n_masters {
            masters.push(r.str()?);
        }
        let n_remap = r.u32()? as usize;
        if n_remap != n_masters + 1 {
            return Err(bad("remap size"));
        }
        let mut remap = vec![0u8; n_remap];
        r.0.read_exact(&mut remap)?;
        opened.push(Plugin { name, masters, remap, file_size: size, file: Mutex::new(File::open(&full)?) });
    }
    let n_records = r.u32()? as usize;
    let mut records = Vec::with_capacity(n_records);
    for _ in 0..n_records {
        records.push(r.loc()?);
    }
    let n_cells = r.u32()? as usize;
    let mut cells = Vec::with_capacity(n_cells);
    for _ in 0..n_cells {
        let form_id = r.u32()?;
        let world = r.u32()?;
        let grid = if r.u8()? == 1 { Some((r.i32()?, r.i32()?)) } else { None };
        let data_flags = r.u8()?;
        let record = r.loc()?;
        let n = r.u32()? as usize;
        let mut children = Vec::with_capacity(n);
        for _ in 0..n {
            children.push(Span { plugin: r.u8()?, offset: r.u32()?, size: r.u32()? });
        }
        cells.push(Cell { form_id, world, grid, data_flags, record, children });
    }
    Ok(Some(Store::from_parts(opened, records, cells, cache_budget, ScanStats::default())))
}
