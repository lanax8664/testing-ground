use std::collections::HashMap;

use esm::plugin::Plugin;
use esm::record::Record;
use esm::types::{sig, FormId, FourCC};

pub const DLG_MAGIC: &[u8; 4] = b"DLG1";
pub const DLG_VERSION: u32 = 3; // c-085: + INFO prompt (RNAM) off/len; c-359 v3: + TCFU follow-up INFO list (start/count into refs)
pub const CTDA_LEN: usize = 28;

const SIG_DIAL: FourCC = FourCC::new(b"DIAL");
const SIG_INFO: FourCC = FourCC::new(b"INFO");
const SIG_QSTI: FourCC = FourCC::new(b"QSTI");
const SIG_TRDT: FourCC = FourCC::new(b"TRDT");
// FalloutNV INFO/TRDT per fopdoc: Emotion Type u32 @0, Emotion Value i32 @4,
// unused[4] @8, Response Number u8 @12, unused[3] @13, Sound FormID @16,
// Flags u8 @20, unused[3] @21.
// https://tes5edit.github.io/fopdoc/FalloutNV/Records/INFO.html
const TRDT_RESPONSE_NUMBER_OFFSET: usize = 12;
const SIG_NAM1: FourCC = FourCC::new(b"NAM1");
const SIG_NAM2: FourCC = FourCC::new(b"NAM2");
const SIG_NAM3: FourCC = FourCC::new(b"NAM3");
const SIG_TCLT: FourCC = FourCC::new(b"TCLT");
const SIG_CTDA: FourCC = FourCC::new(b"CTDA");
const SIG_SCHR: FourCC = FourCC::new(b"SCHR");
const SIG_SCDA: FourCC = FourCC::new(b"SCDA");
const SIG_SCRO: FourCC = FourCC::new(b"SCRO");

#[derive(Debug, Clone)]
pub struct ResponseData {
    pub emotion: u32,
    pub emotion_value: i32,
    /// INFO/TRDT's response number; distinct from the 1-based dialogue page.
    pub response_number: u8,
    pub text: String,
    pub nam2_len: u32,
    pub nam3_len: u32,
}

#[derive(Debug, Clone)]
pub struct ScriptSummary {
    pub has_schr: bool,
    pub scda_len: u32,
    pub scro_count: u32,
}

#[derive(Debug, Clone)]
pub struct InfoData {
    pub form_id: u32,
    pub topic_form_id: u32,
    pub quest_form_id: u32,
    pub flags: u32,
    pub responses: Vec<ResponseData>,
    pub choices: Vec<u32>,
    pub add_topics: Vec<u32>,
    /// c-359: TCFU follow-up INFOs (TESConversationData +0x10; DialogMenu plays the first valid one after this INFO, FindFollowupTopicInfo).
    pub follow_ups: Vec<u32>,
    pub conditions: Vec<[u8; CTDA_LEN]>,
    pub script: ScriptSummary,
    /// c-085: INFO RNAM "prompt" — the line the player clicks (overrides the topic name in the menu)
    pub prompt: String,
}

#[derive(Debug, Clone)]
pub struct TopicData {
    pub form_id: u32,
    pub editor_id: String,
    pub full_name: String,
    pub dial_type: u8,
    pub infos: Vec<InfoData>,
    /// c-359: DIAL QSTI list in record order = the exe's topic quest-info list (TESTopic::InsertQuest 0x006195d0 AddTail; no re-sort).
    pub quest_order: Vec<u32>,
}

#[derive(Debug, Clone)]
pub struct DialogueBake {
    pub npc_form_id: u32,
    pub npc_editor_id: String,
    pub topics: Vec<TopicData>,
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    if off + 4 > b.len() {
        return 0;
    }
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn read_i32_le(b: &[u8], off: usize) -> i32 {
    if off + 4 > b.len() {
        return 0;
    }
    i32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

fn parse_info_record(rec: &Record, topic_fid: u32) -> InfoData {
    let flags = rec
        .get(sig::DATA)
        .and_then(|s| {
            if s.data.len() >= 4 {
                Some(read_u32_le(&s.data, 0))
            } else if !s.data.is_empty() {
                Some(s.data[0] as u32)
            } else {
                None
            }
        })
        .unwrap_or(0);

    let quest_form_id = rec
        .get(SIG_QSTI)
        .filter(|s| s.data.len() >= 4)
        .map(|s| read_u32_le(&s.data, 0))
        .unwrap_or(0);

    let mut responses = Vec::new();
    let mut pending_trdt: Option<(u32, i32, u8)> = None;
    let mut pending_nam2_len: u32 = 0;
    let mut pending_nam3_len: u32 = 0;

    for sub in &rec.subrecords {
        if sub.kind == SIG_TRDT {
            if let Some((emo, val, response_number)) = pending_trdt.take() {
                responses.push(ResponseData {
                    emotion: emo,
                    emotion_value: val,
                    response_number,
                    text: String::new(),
                    nam2_len: pending_nam2_len,
                    nam3_len: pending_nam3_len,
                });
                pending_nam2_len = 0;
                pending_nam3_len = 0;
            }
            let emo = read_u32_le(&sub.data, 0);
            let val = read_i32_le(&sub.data, 4);
            let response_number = sub.data.get(TRDT_RESPONSE_NUMBER_OFFSET).copied().unwrap_or(0);
            pending_trdt = Some((emo, val, response_number));
        } else if sub.kind == SIG_NAM2 {
            pending_nam2_len = sub.data.len() as u32;
        } else if sub.kind == SIG_NAM3 {
            pending_nam3_len = sub.data.len() as u32;
        } else if sub.kind == SIG_NAM1 {
            let text = esm::text::decode_cp1252(
                sub.data
                    .split(|&c| c == 0)
                    .next()
                    .unwrap_or(&sub.data),
            );
            let (emo, val, response_number) = pending_trdt.take().unwrap_or((0, 0, 0));
            responses.push(ResponseData {
                emotion: emo,
                emotion_value: val,
                response_number,
                text,
                nam2_len: pending_nam2_len,
                nam3_len: pending_nam3_len,
            });
            pending_nam2_len = 0;
            pending_nam3_len = 0;
        }
    }
    if let Some((emo, val, response_number)) = pending_trdt.take() {
        responses.push(ResponseData {
            emotion: emo,
            emotion_value: val,
            response_number,
            text: String::new(),
            nam2_len: pending_nam2_len,
            nam3_len: pending_nam3_len,
        });
    }

    let choices = rec
        .get_all(SIG_TCLT)
        .filter(|s| s.data.len() >= 4)
        .map(|s| read_u32_le(&s.data, 0))
        .collect();

    let add_topics = rec
        .get_all(sig::NAME)
        .filter(|s| s.data.len() >= 4)
        .map(|s| read_u32_le(&s.data, 0))
        .collect();

    let mut conditions = Vec::new();
    for sub in rec.get_all(SIG_CTDA) {
        if sub.data.len() >= CTDA_LEN {
            let mut arr = [0u8; CTDA_LEN];
            arr.copy_from_slice(&sub.data[..CTDA_LEN]);
            conditions.push(arr);
        }
    }

    let has_schr = rec.get(SIG_SCHR).is_some();
    let scda_len = rec
        .get(SIG_SCDA)
        .map(|s| s.data.len() as u32)
        .unwrap_or(0);
    let scro_count = rec.get_all(SIG_SCRO).count() as u32;

    InfoData {
        prompt: rec.get(FourCC::new(b"RNAM")).map(|s| s.zstring()).unwrap_or_default(),
        form_id: rec.header.form_id.0,
        topic_form_id: topic_fid,
        quest_form_id,
        flags,
        responses,
        choices,
        add_topics,
        follow_ups: rec.get_all(FourCC::new(b"TCFU")).filter(|s| s.data.len() >= 4).map(|s| read_u32_le(&s.data, 0)).collect(),
        conditions,
        script: ScriptSummary {
            has_schr,
            scda_len,
            scro_count,
        },
    }
}

pub fn build_dialogue_data(plugin: &Plugin, npc_eid: &str) -> Result<DialogueBake, String> {
    // c-276: "_generic_" = the shared GREETING lines not tied to one NPC (no
    // GetIsID == condition): generic settlers, guards, … speak these, chosen at
    // runtime by their other conditions (voice type, faction, location, …).
    let generic = npc_eid == GENERIC_DIALOGUE;
    let npc_fid: FormId = if generic { FormId(0) } else { plugin
        .find_by_editor_id(npc_eid, Some(sig::NPC_)).map_err(|e| e.to_string())?
        .map(|e| e.header.form_id).ok_or_else(|| format!("NPC {} not found", npc_eid))? };


    let mut topics: Vec<TopicData> = Vec::new();
    let mut topic_idx_by_fid: HashMap<u32, usize> = HashMap::new();
    let mut current_topic_idx: Option<usize> = None;

    for entry in plugin.records() {
        let kind = entry.header.kind;
        if kind == SIG_DIAL {
            let rec = plugin
                .record(entry)
                .map_err(|e| format!("failed reading DIAL {:08x}: {e}", entry.header.form_id.0))?;
            // c-075: DIAL DATA = [type, flags]; flag 0x02 "top-level" (player menu) is packed into bit 7 of dial_type
            let dd = rec.get(sig::DATA).map(|s| s.data.clone()).unwrap_or_default();
            let dial_type = dd.first().copied().unwrap_or(0) & 0x7F | if dd.get(1).map_or(false, |f| f & 0x02 != 0) { 0x80 } else { 0 };



            let idx = topics.len();
            let fid = entry.header.form_id.0;
            topic_idx_by_fid.insert(fid, idx);
            topics.push(TopicData {
                form_id: fid,
                editor_id: rec.editor_id().unwrap_or_default(),
                full_name: rec.full_name().unwrap_or_default(),
                dial_type,
                infos: Vec::new(),
                quest_order: rec.get_all(SIG_QSTI).filter(|s| s.data.len() >= 4).map(|s| read_u32_le(&s.data, 0)).collect(),
            });
            current_topic_idx = Some(idx);
        } else if kind == SIG_INFO {
            let target_idx = entry
                .topic
                .and_then(|t| topic_idx_by_fid.get(&t.0).copied())
                .or(current_topic_idx);
            let Some(t_idx) = target_idx else {
                continue;
            };
            let rec = plugin
                .record(entry)
                .map_err(|e| format!("failed reading INFO {:08x}: {e}", entry.header.form_id.0))?;
            let topic_fid = topics[t_idx].form_id;
            if std::env::var("FNV_FIND_INFO").ok().and_then(|s| u32::from_str_radix(&s, 16).ok()) == Some(entry.header.form_id.0) { eprintln!("find-info {:08X}: topic {:08X} {} (entry.topic {:?})", entry.header.form_id.0, topic_fid, topics[t_idx].editor_id, entry.topic); }
            let info = parse_info_record(&rec, topic_fid);
            let matches_npc = info.conditions.iter().any(|c| {
                let func = u16::from_le_bytes([c[8], c[9]]);
                let p1 = u32::from_le_bytes([c[12], c[13], c[14], c[15]]);
                func == 72 && p1 == npc_fid.0
            });
            let generic_match = generic
                && topics[t_idx].form_id == GREETING_TOPIC
                && !info.conditions.iter().any(|c| u16::from_le_bytes([c[8], c[9]]) == 72 && c[0] >> 5 == 0);
            if (!generic && matches_npc) || generic_match {
                topics[t_idx].infos.push(info);
            }
        } else if entry.top_group != SIG_DIAL {
            current_topic_idx = None;
        }
    }

    topics.retain(|t| !t.infos.is_empty());
    // c-359: FindMatchingTopicInfo 0x0061a7d0 walks the INFOs quest by quest in QSTI order, ESM order inside a quest.
    for t in &mut topics {
        let order = t.quest_order.clone();
        t.infos.sort_by_key(|i| order.iter().position(|&q| q == i.quest_form_id).unwrap_or(usize::MAX));
    }

    Ok(DialogueBake {
        npc_form_id: npc_fid.0,
        npc_editor_id: npc_eid.to_string(),
        topics,
    })
}

pub fn serialize_dialogue(bake: &DialogueBake) -> Vec<u8> {
    let mut string_blob: Vec<u8> = Vec::new();
    let mut push_str = |s: &str| -> (u32, u32) {
        let off = string_blob.len() as u32;
        let bytes = s.as_bytes();
        string_blob.extend_from_slice(bytes);
        (off, bytes.len() as u32)
    };

    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(&bake.npc_form_id.to_le_bytes());
    body.extend_from_slice(&(bake.topics.len() as u32).to_le_bytes());

    let mut all_infos: Vec<&InfoData> = Vec::new();
    for topic in &bake.topics {
        let (edid_off, edid_len) = push_str(&topic.editor_id);
        let (full_off, full_len) = push_str(&topic.full_name);
        body.extend_from_slice(&topic.form_id.to_le_bytes());
        body.extend_from_slice(&edid_off.to_le_bytes());
        body.extend_from_slice(&edid_len.to_le_bytes());
        body.extend_from_slice(&full_off.to_le_bytes());
        body.extend_from_slice(&full_len.to_le_bytes());
        body.push(topic.dial_type);
        body.extend_from_slice(&[0u8; 3]);
        body.extend_from_slice(&(topic.infos.len() as u32).to_le_bytes());
        for info in &topic.infos {
            all_infos.push(info);
        }
    }

    body.extend_from_slice(&(all_infos.len() as u32).to_le_bytes());
    let mut all_responses: Vec<&ResponseData> = Vec::new();
    let mut all_refs: Vec<u32> = Vec::new();
    let mut all_ctda: Vec<[u8; CTDA_LEN]> = Vec::new();

    for info in &all_infos {
        let resp_start = all_responses.len() as u32;
        all_responses.extend(info.responses.iter());

        let choice_start = all_refs.len() as u32;
        all_refs.extend_from_slice(&info.choices);

        let add_topic_start = all_refs.len() as u32;
        all_refs.extend_from_slice(&info.add_topics);

        let ctda_start = all_ctda.len() as u32;
        all_ctda.extend_from_slice(&info.conditions);

        body.extend_from_slice(&info.form_id.to_le_bytes());
        body.extend_from_slice(&info.topic_form_id.to_le_bytes());
        body.extend_from_slice(&info.quest_form_id.to_le_bytes());
        body.extend_from_slice(&info.flags.to_le_bytes());
        body.extend_from_slice(&resp_start.to_le_bytes());
        body.extend_from_slice(&(info.responses.len() as u32).to_le_bytes());
        body.extend_from_slice(&choice_start.to_le_bytes());
        body.extend_from_slice(&(info.choices.len() as u32).to_le_bytes());
        body.extend_from_slice(&add_topic_start.to_le_bytes());
        body.extend_from_slice(&(info.add_topics.len() as u32).to_le_bytes());
        body.extend_from_slice(&ctda_start.to_le_bytes());
        body.extend_from_slice(&(info.conditions.len() as u32).to_le_bytes());
        body.push(if info.script.has_schr { 1 } else { 0 });
        body.extend_from_slice(&[0u8; 3]);
        body.extend_from_slice(&info.script.scda_len.to_le_bytes());
        body.extend_from_slice(&info.script.scro_count.to_le_bytes());
        let (pr_off, pr_len) = push_str(&info.prompt); // c-085 DLG1 v2
        body.extend_from_slice(&pr_off.to_le_bytes());
        body.extend_from_slice(&pr_len.to_le_bytes());
        let follow_start = all_refs.len() as u32; // c-359 v3
        all_refs.extend_from_slice(&info.follow_ups);
        body.extend_from_slice(&follow_start.to_le_bytes());
        body.extend_from_slice(&(info.follow_ups.len() as u32).to_le_bytes());
    }

    body.extend_from_slice(&(all_responses.len() as u32).to_le_bytes());
    for r in &all_responses {
        let (txt_off, txt_len) = push_str(&r.text);
        body.extend_from_slice(&r.emotion.to_le_bytes());
        body.extend_from_slice(&r.emotion_value.to_le_bytes());
        body.extend_from_slice(&txt_off.to_le_bytes());
        body.extend_from_slice(&txt_len.to_le_bytes());
        body.extend_from_slice(&r.nam2_len.to_le_bytes());
        body.extend_from_slice(&r.nam3_len.to_le_bytes());
    }

    body.extend_from_slice(&(all_refs.len() as u32).to_le_bytes());
    for fid in &all_refs {
        body.extend_from_slice(&fid.to_le_bytes());
    }

    body.extend_from_slice(&(all_ctda.len() as u32).to_le_bytes());
    for c in &all_ctda {
        body.extend_from_slice(c);
    }

    body.extend_from_slice(&(string_blob.len() as u32).to_le_bytes());
    body.extend_from_slice(&string_blob);

    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(DLG_MAGIC);
    out.extend_from_slice(&DLG_VERSION.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
}

/// c-276: editor-id placeholder for the shared generic greeting table.
pub const GENERIC_DIALOGUE: &str = "_generic_";
/// FalloutNV.esm DIAL GREETING.
pub const GREETING_TOPIC: u32 = 0x0000_00C8;

/// c-276: condition-function histogram of the generic greeting lines.
pub fn generic_condition_histogram(plugin: &Plugin) -> Result<Vec<(u16, usize)>, String> {
    let bake = build_dialogue_data(plugin, GENERIC_DIALOGUE)?;
    let mut counts = std::collections::BTreeMap::new();
    for info in bake.topics.iter().flat_map(|t| &t.infos) {
        for c in &info.conditions { *counts.entry(u16::from_le_bytes([c[8], c[9]])).or_insert(0usize) += 1; }
    }
    let mut out: Vec<(u16, usize)> = counts.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1));
    Ok(out)
}

pub fn bake_dialogue(plugin: &Plugin, npc_eid: &str) -> Result<Vec<u8>, String> {
    let bake = build_dialogue_data(plugin, npc_eid)?;
    Ok(serialize_dialogue(&bake))
}

pub fn run_dialogue_summary(plugin: &Plugin, npc_eid: &str) -> Result<(), String> {
    let bake = build_dialogue_data(plugin, npc_eid)?;
    let total_infos: usize = bake.topics.iter().map(|t| t.infos.len()).sum();
    let total_resps: usize = bake
        .topics
        .iter()
        .flat_map(|t| t.infos.iter())
        .map(|i| i.responses.len())
        .sum();
    let total_ctda: usize = bake
        .topics
        .iter()
        .flat_map(|t| t.infos.iter())
        .map(|i| i.conditions.len())
        .sum();
    println!(
        "dialogue npc={} (0x{:08X}): topics={} infos={} responses={} ctda={}",
        bake.npc_editor_id, bake.npc_form_id, bake.topics.len(), total_infos, total_resps, total_ctda
    );
    for t in &bake.topics {
        println!(
            "  topic 0x{:08X} eid='{}' full='{}' type={} infos={}",
            t.form_id, t.editor_id, t.full_name, t.dial_type, t.infos.len()
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use esm::record::{RecordHeader, Subrecord};

    fn trdt(response_number: u8) -> Subrecord {
        // FalloutNV TRDT is 24 bytes; the response number occupies byte 12.
        let mut data = vec![0u8; 24];
        data[TRDT_RESPONSE_NUMBER_OFFSET] = response_number;
        Subrecord { kind: SIG_TRDT, data }
    }

    #[test]
    fn info_response_numbers_select_source_suffixes_and_keep_page_order() {
        let rec = Record {
            header: RecordHeader {
                kind: SIG_INFO,
                data_size: 92,
                flags: 0,
                form_id: FormId(0x0012_3456),
                revision: 0,
                version: 0,
                unknown: 0,
            },
            subrecords: vec![
                trdt(2),
                Subrecord { kind: SIG_NAM1, data: b"line two\0".to_vec() },
                trdt(3),
                Subrecord { kind: SIG_NAM1, data: b"line three\0".to_vec() },
            ],
        };

        let info = parse_info_record(&rec, 0x0000_0001);
        assert_eq!(
            info.responses.iter().map(|r| r.response_number).collect::<Vec<_>>(),
            vec![2, 3]
        );

        let paths: Vec<String> = info.responses.iter().map(|response| {
            crate::voice::response_source_path(
                "docmitchell",
                "vfreeformg",
                "greeting",
                info.form_id,
                response.response_number,
            )
        }).collect();
        assert!(paths[0].ends_with("_2.ogg"));
        assert!(paths[1].ends_with("_3.ogg"));

        // vita-house requests page index + 1, so output PCM names stay sequential.
        assert_eq!(crate::voice::pcm_file_name(info.form_id, 0), "00123456_1.pcm");
        assert_eq!(crate::voice::pcm_file_name(info.form_id, 1), "00123456_2.pcm");
    }
}

