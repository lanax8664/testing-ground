//! Report texture payload formats and mip metadata from a VPAK cell pack.
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::path::Path;

#[derive(Default)]
struct FormatStats {
    count: usize,
    payload_bytes: u64,
    mip_counts: BTreeMap<u16, usize>,
}

fn format_name(fourcc: [u8; 4]) -> String {
    if fourcc.iter().all(|byte| (0x20..=0x7e).contains(byte)) {
        String::from_utf8_lossy(&fourcc).into_owned()
    } else {
        format!("0x{:02X}{:02X}{:02X}{:02X}", fourcc[0], fourcc[1], fourcc[2], fourcc[3])
    }
}

fn stats_text(bytes: &[u8]) -> Result<String, String> {
    let pak = vpak::Pak::parse(bytes).map_err(|error| format!("parsing VPAK: {error}"))?;
    let mut formats = BTreeMap::<[u8; 4], FormatStats>::new();
    let mut payload_bytes = 0u64;

    for texture in &pak.textures {
        let stats = formats.entry(texture.fourcc).or_default();
        stats.count += 1;
        stats.payload_bytes = stats.payload_bytes.saturating_add(texture.data_len as u64);
        *stats.mip_counts.entry(texture.mips).or_default() += 1;
        payload_bytes = payload_bytes.saturating_add(texture.data_len as u64);
    }

    let mut report = String::new();
    let _ = writeln!(
        &mut report,
        "VPAK v{}: file_bytes={} textures={} texture_payload_bytes={}",
        pak.version,
        bytes.len(),
        pak.textures.len(),
        payload_bytes,
    );
    if formats.is_empty() {
        let _ = writeln!(&mut report, "  (no textures)");
    }
    for (fourcc, stats) in formats {
        let mip_histogram = stats
            .mip_counts
            .iter()
            .map(|(mips, count)| format!("{mips}:{count}"))
            .collect::<Vec<_>>()
            .join(",");
        let _ = writeln!(
            &mut report,
            "  {}: count={} payload_bytes={} mip_levels=[{}]",
            format_name(fourcc),
            stats.count,
            stats.payload_bytes,
            mip_histogram,
        );
    }
    Ok(report)
}

pub fn run(pack_path: &str, out_dir: &Path) -> Result<(), String> {
    if pack_path.is_empty() {
        return Err("usage: fnv-bake tex-stats <pack.vpak>".to_owned());
    }
    let requested = Path::new(pack_path);
    let path = if requested.is_absolute() || requested.exists() {
        requested.to_path_buf()
    } else {
        out_dir.join(requested)
    };
    let bytes = fs::read(&path).map_err(|error| format!("reading {}: {error}", path.display()))?;
    let report = stats_text(&bytes)?;
    print!("{report}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_pack() -> Vec<u8> {
        let mut writer = vpak::PakWriter::new();
        // Two DXT1 entries with different retained mip counts.
        writer.add_texture(*b"DXT1", 4, 4, 2, 0x11, vec![0; 16]);
        writer.add_texture(*b"DXT1", 4, 4, 1, 0x12, vec![0; 8]);
        writer.add_texture(*b"DXT5", 4, 4, 1, 0x13, vec![0; 16]);
        writer.add_texture(*b"RGBA", 2, 2, 1, 0x14, vec![0; 16]);
        writer.build()
    }

    #[test]
    fn reports_formats_payload_bytes_and_mip_distribution() {
        let bytes = fixture_pack();
        let report = stats_text(&bytes).unwrap();
        assert!(report.contains("VPAK v2"));
        assert!(report.contains("textures=4"));
        assert!(report.contains("texture_payload_bytes=56"));
        assert!(report.contains("DXT1: count=2 payload_bytes=24 mip_levels=[1:1,2:1]"));
        assert!(report.contains("DXT5: count=1 payload_bytes=16 mip_levels=[1:1]"));
        assert!(report.contains("RGBA: count=1 payload_bytes=16 mip_levels=[1:1]"));
    }

    #[test]
    fn reports_empty_texture_table() {
        let bytes = vpak::PakWriter::new().build();
        let report = stats_text(&bytes).unwrap();
        assert!(report.contains("textures=0"));
        assert!(report.contains("texture_payload_bytes=0"));
        assert!(report.contains("(no textures)"));
    }

    #[test]
    fn rejects_non_vpak_input() {
        assert!(stats_text(b"not a vpak").is_err());
    }
}
