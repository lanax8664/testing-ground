use esm::plugin::Plugin;
use esm::types::{sig, FourCC};

pub const QST_MAGIC: &[u8; 4] = b"QST1";
pub const QST_VERSION: u32 = 1;

const SIG_INDX: FourCC = FourCC::new(b"INDX");
const SIG_QSDT: FourCC = FourCC::new(b"QSDT");
const SIG_QOBJ: FourCC = FourCC::new(b"QOBJ");
const SIG_NNAM: FourCC = FourCC::new(b"NNAM");
const SIG_QSTA: FourCC = FourCC::new(b"QSTA");
const SIG_SCHR: FourCC = FourCC::new(b"SCHR");
const SIG_SCDA: FourCC = FourCC::new(b"SCDA");
const SIG_SCRO: FourCC = FourCC::new(b"SCRO");

#[derive(Debug, Clone)]
pub struct StageBake {
    pub index: u16,
    pub flags: u8,
    pub log_text: String,
    pub has_script: bool,
    pub scda_len: u32,
    pub scro_count: u32,
}

#[derive(Debug, Clone)]
pub struct TargetBake {
    pub target_id: u32,
    pub flags: u32,
}

#[derive(Debug, Clone)]
pub struct ObjectiveBake {
    pub index: u32,
    pub display_text: String,
    pub targets: Vec<TargetBake>,
}

#[derive(Debug, Clone)]
pub struct QuestBake {
    pub form_id: u32,
    pub editor_id: String,
    pub full_name: String,
    pub stages: Vec<StageBake>,
    pub objectives: Vec<ObjectiveBake>,
}

fn read_u16_le(b: &[u8], off: usize) -> u16 {
    if off + 2 > b.len() {
        return 0;
    }
    u16::from_le_bytes([b[off], b[off + 1]])
}

fn read_u32_le(b: &[u8], off: usize) -> u32 {
    if off + 4 > b.len() {
        return 0;
    }
    u32::from_le_bytes([b[off], b[off + 1], b[off + 2], b[off + 3]])
}

pub fn bake_quests(plugin: &Plugin) -> Result<Vec<u8>, String> {
    // c-073: FNV_QUESTS="VCG01,VCG02" limits the bake (the runtime QuestLog holds MAX_QUESTS)
    let only: Vec<String> = std::env::var("FNV_QUESTS").unwrap_or_default().split(',').filter(|s| !s.is_empty()).map(|s| s.to_string()).collect();
    let mut quests: Vec<QuestBake> = Vec::new();

    for entry in plugin.records_of_type(sig::QUST) {
        let rec = plugin
            .record(entry)
            .map_err(|e| format!("failed reading QUST {:08x}: {e}", entry.header.form_id.0))?;

        let eid = rec.editor_id().unwrap_or_default();
        let full = rec.full_name().unwrap_or_default();
        if !only.is_empty() && !only.iter().any(|o| o.eq_ignore_ascii_case(&eid)) { continue; }

        let mut stages: Vec<StageBake> = Vec::new();
        let mut objectives: Vec<ObjectiveBake> = Vec::new();

        #[derive(Clone, Copy, PartialEq, Eq)]
        enum Section {
            None,
            Stage,
            Objective,
        }
        let mut sec = Section::None;

        for sub in &rec.subrecords {
            if sub.kind == SIG_INDX {
                if sec == Section::Stage {
                    if let Some(last) = stages.last_mut() {
                        last.scda_len = 0; // finalized below when needed
                    }
                }
                let idx = read_u16_le(&sub.data, 0);
                stages.push(StageBake {
                    index: idx,
                    flags: 0,
                    log_text: String::new(),
                    has_script: false,
                    scda_len: 0,
                    scro_count: 0,
                });
                sec = Section::Stage;
            } else if sub.kind == SIG_QOBJ {
                let obj_idx = read_u32_le(&sub.data, 0);
                objectives.push(ObjectiveBake {
                    index: obj_idx,
                    display_text: String::new(),
                    targets: Vec::new(),
                });
                sec = Section::Objective;
            } else if sec == Section::Stage {
                if let Some(st) = stages.last_mut() {
                    if sub.kind == SIG_QSDT && !sub.data.is_empty() {
                        st.flags = sub.data[0];
                    } else if sub.kind == sig::CNAM {
                        st.log_text = esm::text::decode_cp1252(
                            sub.data.split(|&b| b == 0).next().unwrap_or(&sub.data),
                        );
                    } else if sub.kind == SIG_SCHR {
                        st.has_script = true;
                    } else if sub.kind == SIG_SCDA {
                        st.has_script = true;
                        st.scda_len = sub.data.len() as u32;
                    } else if sub.kind == SIG_SCRO {
                        st.scro_count += 1;
                    }
                }
            } else if sec == Section::Objective {
                if let Some(obj) = objectives.last_mut() {
                    if sub.kind == SIG_NNAM {
                        obj.display_text = esm::text::decode_cp1252(
                            sub.data.split(|&b| b == 0).next().unwrap_or(&sub.data),
                        );
                    } else if sub.kind == SIG_QSTA && sub.data.len() >= 8 {
                        obj.targets.push(TargetBake {
                            target_id: read_u32_le(&sub.data, 0),
                            flags: read_u32_le(&sub.data, 4),
                        });
                    }
                }
            }
        }

        quests.push(QuestBake {
            form_id: entry.header.form_id.0,
            editor_id: eid,
            full_name: full,
            stages,
            objectives,
        });
    }

    let mut strings: Vec<u8> = Vec::new();
    let mut push_str = |s: &str| -> (u32, u32) {
        let off = strings.len() as u32;
        let b = s.as_bytes();
        strings.extend_from_slice(b);
        (off, b.len() as u32)
    };

    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(&(quests.len() as u32).to_le_bytes());

    let mut flat_stages: Vec<(u32, &StageBake)> = Vec::new();
    let mut flat_objs: Vec<(u32, &ObjectiveBake)> = Vec::new();
    let mut flat_targets: Vec<&TargetBake> = Vec::new();

    for q in &quests {
        let (eid_off, eid_len) = push_str(&q.editor_id);
        let (full_off, full_len) = push_str(&q.full_name);
        let st_start = flat_stages.len() as u32;
        for st in &q.stages {
            flat_stages.push((q.form_id, st));
        }
        let obj_start = flat_objs.len() as u32;
        for ob in &q.objectives {
            flat_objs.push((q.form_id, ob));
        }

        body.extend_from_slice(&q.form_id.to_le_bytes());
        body.extend_from_slice(&eid_off.to_le_bytes());
        body.extend_from_slice(&eid_len.to_le_bytes());
        body.extend_from_slice(&full_off.to_le_bytes());
        body.extend_from_slice(&full_len.to_le_bytes());
        body.extend_from_slice(&st_start.to_le_bytes());
        body.extend_from_slice(&(q.stages.len() as u32).to_le_bytes());
        body.extend_from_slice(&obj_start.to_le_bytes());
        body.extend_from_slice(&(q.objectives.len() as u32).to_le_bytes());
    }

    body.extend_from_slice(&(flat_stages.len() as u32).to_le_bytes());
    for (q_fid, st) in &flat_stages {
        let (log_off, log_len) = push_str(&st.log_text);
        body.extend_from_slice(&q_fid.to_le_bytes());
        body.extend_from_slice(&(st.index as u32).to_le_bytes());
        body.push(st.flags);
        body.push(if st.has_script { 1 } else { 0 });
        body.extend_from_slice(&[0u8; 2]);
        body.extend_from_slice(&st.scda_len.to_le_bytes());
        body.extend_from_slice(&st.scro_count.to_le_bytes());
        body.extend_from_slice(&log_off.to_le_bytes());
        body.extend_from_slice(&log_len.to_le_bytes());
    }

    body.extend_from_slice(&(flat_objs.len() as u32).to_le_bytes());
    for (q_fid, ob) in &flat_objs {
        let (txt_off, txt_len) = push_str(&ob.display_text);
        let t_start = flat_targets.len() as u32;
        flat_targets.extend(ob.targets.iter());
        body.extend_from_slice(&q_fid.to_le_bytes());
        body.extend_from_slice(&ob.index.to_le_bytes());
        body.extend_from_slice(&txt_off.to_le_bytes());
        body.extend_from_slice(&txt_len.to_le_bytes());
        body.extend_from_slice(&t_start.to_le_bytes());
        body.extend_from_slice(&(ob.targets.len() as u32).to_le_bytes());
    }

    body.extend_from_slice(&(flat_targets.len() as u32).to_le_bytes());
    for t in &flat_targets {
        body.extend_from_slice(&t.target_id.to_le_bytes());
        body.extend_from_slice(&t.flags.to_le_bytes());
    }

    body.extend_from_slice(&(strings.len() as u32).to_le_bytes());
    body.extend_from_slice(&strings);

    let mut out = Vec::with_capacity(12 + body.len());
    out.extend_from_slice(QST_MAGIC);
    out.extend_from_slice(&QST_VERSION.to_le_bytes());
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    Ok(out)
}

