//! c-083: bake an NPC's voice lines from the owner's Voices BSAs to small PCM files for the Vita.
//! For every INFO response of the NPC's dialogue (dialogue_gem), the original path rule (sound.rs
//! voice_path: voice type from NPC_ VTCK, quest + topic EDIDs, info form id, response number) is read,
//! the Ogg Vorbis decoded with lewton and written as `voice/<INFO 8 hex>_<n>.pcm`:
//! "VPC1", u32 sample rate, u32 sample count, then i16 mono little-endian samples.

use std::io::Cursor;

pub fn run(plugin: &esm::Plugin, arch: &crate::bake::ArchiveSet, npc: &str, out: &std::path::Path) -> Result<(), String> {
    let d = crate::dialogue_gem::build_dialogue_data(plugin, npc)?;
    let vt = crate::sound::voice_type_of(plugin, d.npc_form_id).ok_or("NPC has no voice type")?;
    let dir = out.join("voice");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let eid = |fid: u32| plugin.get(esm::FormId(fid)).and_then(|e| plugin.editor_id_of(e).ok().flatten()).unwrap_or_default();
    let (mut ok, mut missing, mut bad, mut bytes) = (0usize, 0usize, 0usize, 0usize);
    for t in &d.topics {
        for info in &t.infos {
            let q = eid(info.quest_form_id);
            for (page_index, response) in info.responses.iter().enumerate() {
                let path = response_source_path(&vt, &q, &t.editor_id, info.form_id, response.response_number);
                let Some((ogg, _)) = arch.read(&path) else { missing += 1; if std::env::var_os("FNV_VOICE_MISSING").is_some() { eprintln!("MISSING {path}"); } continue }; // c-177
                match decode(&ogg) {
                    Ok((rate, pcm)) => {
                        let mut b = b"VPC1".to_vec();
                        b.extend_from_slice(&rate.to_le_bytes());
                        b.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
                        for s in &pcm { b.extend_from_slice(&s.to_le_bytes()); }
                        bytes += b.len();
                        std::fs::write(dir.join(pcm_file_name(info.form_id, page_index)), &b).map_err(|e| e.to_string())?;
                        ok += 1;
                    }
                    Err(e) => { bad += 1; if bad <= 3 { eprintln!("decode {path}: {e}"); } }
                }
            }
        }
    }
    println!("voice {npc} ({vt}): {ok} lines baked ({bytes} bytes), {missing} missing, {bad} undecodable → {}", dir.display());
    Ok(())
}


/// Resolve the archive filename with the response number stored in INFO/TRDT.
pub(crate) fn response_source_path(
    voicetype: &str,
    quest: &str,
    topic: &str,
    info_form_id: u32,
    response_number: u8,
) -> String {
    crate::sound::voice_path(voicetype, quest, topic, info_form_id, response_number as u32)
}

/// Keep the PCM filename aligned with vita-house's zero-based response page.
pub(crate) fn pcm_file_name(info_form_id: u32, page_index: usize) -> String {
    format!("{:08X}_{}.pcm", info_form_id, page_index + 1)
}

/// Ogg Vorbis → (sample rate, mono i16); stereo files keep the first channel.
fn decode(ogg: &[u8]) -> Result<(u32, Vec<i16>), String> {
    let mut r = lewton::inside_ogg::OggStreamReader::new(Cursor::new(ogg)).map_err(|e| format!("{e:?}"))?;
    let rate = r.ident_hdr.audio_sample_rate;
    let ch = r.ident_hdr.audio_channels.max(1) as usize;
    let mut out = Vec::new();
    while let Some(p) = r.read_dec_packet_itl().map_err(|e| format!("{e:?}"))? {
        out.extend(p.iter().step_by(ch).copied());
    }
    Ok((rate, out))
}
