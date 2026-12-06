//! nvv-voicepak: packs the cooked voice files (`cooked/voice/xx/<hash>.ogg`, from
//! `nvv-voices` and `nvv-dialogue`) into a few big files: the Vita's FTP spends about a
//! second on each small file (51,582 voice files would take hours), and a single 1.3 GB file
//! was cut off by the Vita twice (2026-11-28), so the data goes in 32 MiB parts
//! (`cooked/voice/voices.000`, `.001`, ...; a voice never straddles two) with an index,
//! `cooked/voice/voices.idx`.
//!
//! Existing entries in `voices.idx` are merged with any new/updated loose `.ogg` files on
//! disk; packed loose files (and empty shard folders) are deleted once verified unless
//! `--keep-loose` is passed.
//!
//! Index format (little endian): `NVVP`, version 2 (u32), entry count (u32), 257 u32 bucket
//! starts (entries whose hash's low byte is b are `start[b]..start[b + 1]`), then the entries
//! sorted by (low byte, hash), each hash (u64), part (u16), padding (u16), offset in the part
//! (u32), length (u32).
//!
//! Usage: nvv-voicepak [--keep-loose] <cooked dir>

use std::collections::HashMap;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

const PART_BYTES: u64 = 32 << 20;
const HEADER_BYTES: usize = 12 + 257 * 4;
const ENTRY_BYTES: usize = 20;

#[derive(Clone, Copy)]
struct OldEntry {
    hash: u64,
    part: u16,
    offset: u32,
    len: u32,
}

enum Source {
    Loose(PathBuf, u64),
    Packed(OldEntry),
}

struct Stats {
    count: usize,
    total_bytes: u64,
    parts: usize,
    idx_bytes: usize,
    cleaned: usize,
}

fn parse_existing_index(voice: &Path) -> Option<(Vec<OldEntry>, usize)> {
    let bytes = std::fs::read(voice.join("voices.idx")).ok()?;
    if bytes.len() < HEADER_BYTES || &bytes[0..4] != b"NVVP" || u32::from_le_bytes(bytes[4..8].try_into().ok()?) != 2 {
        return None;
    }
    let n = u32::from_le_bytes(bytes[8..12].try_into().ok()?) as usize;
    let body = bytes.get(HEADER_BYTES..HEADER_BYTES + n * ENTRY_BYTES)?;
    let mut entries = Vec::with_capacity(n);
    let mut max_parts = 0usize;
    for c in body.chunks_exact(ENTRY_BYTES) {
        let part = u16::from_le_bytes(c[8..10].try_into().unwrap());
        max_parts = max_parts.max(part as usize + 1);
        entries.push(OldEntry {
            hash: u64::from_le_bytes(c[0..8].try_into().unwrap()),
            part,
            offset: u32::from_le_bytes(c[12..16].try_into().unwrap()),
            len: u32::from_le_bytes(c[16..20].try_into().unwrap()),
        });
    }
    Some((entries, max_parts))
}

fn pack_voices(voice: &Path, clean_loose: bool) -> io::Result<Stats> {
    let existing = parse_existing_index(voice);
    let old_parts = existing.as_ref().map_or(0, |(_, p)| *p);

    let mut loose: Vec<(u64, PathBuf, u64)> = Vec::new();
    let mut shards: Vec<PathBuf> = Vec::new();
    for shard in std::fs::read_dir(voice)?.flatten() {
        if !shard.path().is_dir() {
            continue;
        }
        shards.push(shard.path());
        for f in std::fs::read_dir(shard.path())?.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            let Some(h) = name.strip_suffix(".ogg").and_then(|h| u64::from_str_radix(h, 16).ok()) else { continue };
            loose.push((h, f.path(), f.metadata().map_or(0, |m| m.len())));
        }
    }
    loose.sort_by_key(|f| (f.0 & 0xFF, f.0));
    loose.dedup_by_key(|f| f.0);

    let loose_set: HashMap<u64, ()> = loose.iter().map(|(h, _, _)| (*h, ())).collect();
    let mut items: Vec<(u64, u64, Source)> = loose.iter().map(|(h, p, l)| (*h, *l, Source::Loose(p.clone(), *l))).collect();
    if let Some((old_entries, _)) = &existing {
        for &e in old_entries {
            if !loose_set.contains_key(&e.hash) {
                items.push((e.hash, e.len as u64, Source::Packed(e)));
            }
        }
    }
    items.sort_by_key(|f| (f.0 & 0xFF, f.0));

    let n = items.len();
    let mut place: Vec<(u16, u32)> = Vec::with_capacity(n);
    let (mut part, mut off) = (0u16, 0u64);
    for (_, len, _) in &items {
        if off > 0 && off + *len > PART_BYTES {
            part += 1;
            off = 0;
        }
        place.push((part, off as u32));
        off += *len;
    }
    let part_count = if n == 0 { 0 } else { part as usize + 1 };

    let mut starts = [0u32; 257];
    for (h, _, _) in &items {
        starts[(*h & 0xFF) as usize + 1] += 1;
    }
    for b in 1..257 {
        starts[b] += starts[b - 1];
    }
    let mut idx: Vec<u8> = Vec::with_capacity(HEADER_BYTES + n * ENTRY_BYTES);
    idx.extend_from_slice(b"NVVP");
    idx.extend_from_slice(&2u32.to_le_bytes());
    idx.extend_from_slice(&(n as u32).to_le_bytes());
    for s in starts {
        idx.extend_from_slice(&s.to_le_bytes());
    }
    for ((h, len, _), (p, o)) in items.iter().zip(&place) {
        idx.extend_from_slice(&h.to_le_bytes());
        idx.extend_from_slice(&p.to_le_bytes());
        idx.extend_from_slice(&0u16.to_le_bytes());
        idx.extend_from_slice(&o.to_le_bytes());
        idx.extend_from_slice(&(*len as u32).to_le_bytes());
    }

    let mut total = 0u64;
    let mut staged: Vec<(u16, PathBuf)> = Vec::new();
    {
        let mut readers: HashMap<u16, std::fs::File> = HashMap::new();
        let mut current: Option<(u16, io::BufWriter<std::fs::File>)> = None;
        for ((_, len, src), (p, _)) in items.iter().zip(&place) {
            if current.as_ref().map(|c| c.0) != Some(*p) {
                if let Some((_, mut w)) = current.take() {
                    w.flush()?;
                }
                let tmp = voice.join(format!("voices.{p:03}.new"));
                let file = std::fs::File::create(&tmp)?;
                staged.push((*p, tmp));
                current = Some((*p, io::BufWriter::with_capacity(1 << 20, file)));
            }
            let bytes = match src {
                Source::Loose(path, expected) => {
                    let b = std::fs::read(path)?;
                    if b.len() as u64 != *expected {
                        return Err(io::Error::new(io::ErrorKind::Other, format!("{} changed size", path.display())));
                    }
                    b
                }
                Source::Packed(e) => {
                    let f = match readers.entry(e.part) {
                        std::collections::hash_map::Entry::Occupied(o) => o.into_mut(),
                        std::collections::hash_map::Entry::Vacant(v) => v.insert(std::fs::File::open(voice.join(format!("voices.{:03}", e.part)))?),
                    };
                    f.seek(SeekFrom::Start(e.offset as u64))?;
                    let mut b = vec![0u8; e.len as usize];
                    f.read_exact(&mut b)?;
                    b
                }
            };
            current.as_mut().unwrap().1.write_all(&bytes)?;
            total += *len;
        }
        if let Some((_, mut w)) = current.take() {
            w.flush()?;
        }
        // All reader and writer File handles drop at end of block before renaming on Windows.
    }

    for (p, tmp) in staged {
        let dst = voice.join(format!("voices.{p:03}"));
        if dst.exists() {
            let _ = std::fs::remove_file(&dst);
        }
        std::fs::rename(&tmp, &dst)?;
    }
    for stale in part_count..old_parts {
        let _ = std::fs::remove_file(voice.join(format!("voices.{stale:03}")));
    }
    let idx_tmp = voice.join("voices.idx.tmp");
    std::fs::write(&idx_tmp, &idx)?;
    let idx_dst = voice.join("voices.idx");
    if idx_dst.exists() {
        let _ = std::fs::remove_file(&idx_dst);
    }
    std::fs::rename(&idx_tmp, &idx_dst)?;

    let mut cleaned = 0usize;
    if clean_loose && !loose.is_empty() {
        let verified = parse_existing_index(voice).is_some_and(|(e, _)| e.len() == n);
        if verified {
            for (_, path, _) in &loose {
                if std::fs::remove_file(path).is_ok() {
                    cleaned += 1;
                }
            }
            for shard in shards {
                let _ = std::fs::remove_dir(&shard);
            }
        }
    }

    Ok(Stats { count: n, total_bytes: total, parts: part_count, idx_bytes: idx.len(), cleaned })
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let keep_loose = args.iter().any(|a| a == "--keep-loose");
    let Some(dir) = args.iter().find(|a| !a.starts_with('-')) else {
        eprintln!("usage: nvv-voicepak [--keep-loose] <cooked dir>");
        std::process::exit(2);
    };
    let t = std::time::Instant::now();
    let voice = Path::new(dir).join("voice");
    match pack_voices(&voice, !keep_loose) {
        Ok(s) => println!(
            "voices: {} files, {:.1} MiB in {} parts of up to 32 MiB, index {:.0} KiB ({} loose cleaned), in {:.1} s",
            s.count,
            s.total_bytes as f64 / 1048576.0,
            s.parts,
            s.idx_bytes as f64 / 1024.0,
            s.cleaned,
            t.elapsed().as_secs_f32()
        ),
        Err(e) => {
            eprintln!("nvv-voicepak: {e}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_packed(voice: &Path, hash: u64) -> Option<Vec<u8>> {
        let (entries, _) = parse_existing_index(voice)?;
        let e = entries.into_iter().find(|e| e.hash == hash)?;
        let mut f = std::fs::File::open(voice.join(format!("voices.{:03}", e.part))).ok()?;
        f.seek(SeekFrom::Start(e.offset as u64)).ok()?;
        let mut b = vec![0u8; e.len as usize];
        f.read_exact(&mut b).ok()?;
        Some(b)
    }

    #[test]
    fn clean_and_incremental_voice_merge() {
        let voice = std::env::temp_dir().join(format!("nvv_voicepak_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&voice);
        std::fs::create_dir_all(voice.join("01")).unwrap();
        std::fs::create_dir_all(voice.join("02")).unwrap();
        std::fs::write(voice.join("01").join("0000000000000001.ogg"), b"voice_one").unwrap();
        std::fs::write(voice.join("02").join("0000000000000002.ogg"), b"voice_two").unwrap();

        let s1 = pack_voices(&voice, true).unwrap();
        assert_eq!((s1.count, s1.cleaned, s1.parts), (2, 2, 1));
        assert!(!voice.join("01").exists());
        assert!(!voice.join("02").exists());

        // Incremental recook: overwrite hash 2 and add hash 3, keeping hash 1 from the pack.
        std::fs::create_dir_all(voice.join("02")).unwrap();
        std::fs::create_dir_all(voice.join("03")).unwrap();
        std::fs::write(voice.join("02").join("0000000000000002.ogg"), b"voice_two_v2").unwrap();
        std::fs::write(voice.join("03").join("0000000000000003.ogg"), b"voice_three").unwrap();

        let s2 = pack_voices(&voice, true).unwrap();
        assert_eq!((s2.count, s2.cleaned, s2.parts), (3, 2, 1));
        assert_eq!(read_packed(&voice, 1).as_deref(), Some(&b"voice_one"[..]));
        assert_eq!(read_packed(&voice, 2).as_deref(), Some(&b"voice_two_v2"[..]));
        assert_eq!(read_packed(&voice, 3).as_deref(), Some(&b"voice_three"[..]));
        let _ = std::fs::remove_dir_all(&voice);
    }
}
