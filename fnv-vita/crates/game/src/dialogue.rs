use crate::conditions::{eval_conditions, EvalDiagnostics, World, CTDA_SIZE};

pub const MAX_TOPICS: usize = 256;
pub const MAX_INFOS: usize = 512;
pub const MAX_CHOICES: usize = 16;
pub const MAX_RESPONSES: usize = 512;
pub const MAX_CTDA_POOL: usize = 2048;
pub const MAX_REFS_POOL: usize = 512;
pub const MAX_TEXT_BYTES: usize = 131072;
/// c-276: upper bound on DLG1 counts (corrupt-file guard; tables are sized per file).
pub const DLG_SANITY_LIMIT: usize = 1 << 20;

pub const DLG_MAGIC: &[u8; 4] = b"DLG1";
pub const DLG_VERSION: u32 = 3; // c-085: + INFO prompt (RNAM); c-359 v3: + TCFU follow-ups

// DIAL DATA type codes in FNV/FO3
pub const DIAL_TYPE_TOPIC: u8 = 0;
/// c-075: bit 7 of dial_type = DIAL DATA flag 0x02 (top-level, shown in the player menu)
pub const DIAL_TOP_LEVEL: u8 = 0x80;
pub const GREETING_FID: u32 = 0x0000_00C8;
pub const DIAL_TYPE_CONVERSATION: u8 = 1; // GREETING / conversation
pub const DIAL_TYPE_COMBAT: u8 = 2;
pub const DIAL_TYPE_PERSUASION: u8 = 3;
pub const DIAL_TYPE_DETECTION: u8 = 4;
pub const DIAL_TYPE_SERVICE: u8 = 5;
pub const DIAL_TYPE_MISC: u8 = 6;
pub const DIAL_TYPE_RADIO: u8 = 7;

// INFO DATA flags in FNV/FO3
pub const INFO_FLAG_GOODBYE: u32 = 1 << 0;
pub const INFO_FLAG_RANDOM: u32 = 1 << 1;
pub const INFO_FLAG_SAY_ONCE: u32 = 1 << 2;
pub const INFO_FLAG_RUN_IMMEDIATELY: u32 = 1 << 5;

pub trait DialogueHooks {
    fn on_info_said(&mut self, _info_id: u32) {}
    fn on_topic_added(&mut self, _topic_id: u32) {}
}

pub struct NoopHooks;
impl DialogueHooks for NoopHooks {}

#[derive(Debug, Clone, Copy, Default)]
pub struct TopicEntry {
    pub form_id: u32,
    pub text_off: u32,
    pub text_len: u32,
    pub dial_type: u8,
    pub info_start: u32,
    pub info_count: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ResponseEntry {
    pub emotion: u32,
    pub emotion_value: i32,
    pub text_off: u32,
    pub text_len: u32,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct InfoEntry {
    pub form_id: u32,
    pub quest_form_id: u32,
    pub flags: u32,
    pub resp_start: u32,
    pub resp_count: u32,
    pub choice_start: u32,
    pub choice_count: u32,
    pub add_topic_start: u32,
    pub add_topic_count: u32,
    pub ctda_start: u32,
    pub ctda_count: u32,
    /// c-085: INFO prompt (RNAM) in text_buf; len 0 = none
    pub prompt_off: u32,
    pub prompt_len: u32,
    /// c-359: TCFU follow-up INFO form ids in refs (v3; 0 = none).
    pub follow_start: u32,
    pub follow_count: u32,
}

pub struct DialogueTable {
    pub npc_form_id: u32,
    pub topics: Vec<TopicEntry>,
    pub topic_count: usize,
    pub infos: Vec<InfoEntry>,
    pub info_count: usize,
    pub responses: Vec<ResponseEntry>,
    pub response_count: usize,
    pub refs: Vec<u32>,
    pub ref_count: usize,
    pub ctda: Vec<[u8; CTDA_SIZE]>,
    pub ctda_count: usize,
    pub text_buf: Vec<u8>,
    pub text_len: usize,
}

impl Default for DialogueTable {
    fn default() -> Self {
        Self::new()
    }
}

impl DialogueTable {
    /// c-276: storage is sized from each DLG1 file (the shared generic greeting
    /// table has ~2k infos and ~740 KB of text; one NPC's table is small).
    pub fn new() -> Self {
        Self {
            npc_form_id: 0,
            topics: Vec::new(),
            topic_count: 0,
            infos: Vec::new(),
            info_count: 0,
            responses: Vec::new(),
            response_count: 0,
            refs: Vec::new(),
            ref_count: 0,
            ctda: Vec::new(),
            ctda_count: 0,
            text_buf: Vec::new(),
            text_len: 0,
        }
    }

    pub fn topic_label(&self, t: &TopicEntry) -> &str {
        let start = t.text_off as usize;
        let end = (start + t.text_len as usize).min(self.text_len);
        core::str::from_utf8(&self.text_buf[start..end]).unwrap_or("")
    }

    pub fn response_text(&self, r: &ResponseEntry) -> &str {
        let start = r.text_off as usize;
        let end = (start + r.text_len as usize).min(self.text_len);
        core::str::from_utf8(&self.text_buf[start..end]).unwrap_or("")
    }

    pub fn find_topic_index(&self, form_id: u32) -> Option<usize> {
        (0..self.topic_count).find(|&i| self.topics[i].form_id == form_id)
    }

    pub fn parse_dlg1(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() < 12 {
            return Err("DLG1 header too short");
        }
        if &bytes[0..4] != DLG_MAGIC {
            return Err("bad DLG1 magic");
        }
        let ver = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if !(1..=DLG_VERSION).contains(&ver) { // c-085: v1 (no prompts) still loads
            return Err("unsupported DLG1 version");
        }
        let body_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        if 12 + body_len > bytes.len() {
            return Err("DLG1 truncated body");
        }
        let buf = &bytes[12..12 + body_len];
        let mut p = 0usize;

        let take_u32 = |pos: &mut usize| -> Result<u32, &'static str> {
            if *pos + 4 > buf.len() {
                return Err("DLG1 eof u32");
            }
            let v = u32::from_le_bytes([buf[*pos], buf[*pos + 1], buf[*pos + 2], buf[*pos + 3]]);
            *pos += 4;
            Ok(v)
        };

        self.npc_form_id = take_u32(&mut p)?;
        let n_topics = take_u32(&mut p)? as usize;
        if n_topics > DLG_SANITY_LIMIT {
            return Err("too many DLG1 topics");
        }
        self.topics = vec![TopicEntry::default(); n_topics];
        self.topic_count = n_topics;

        struct RawTopic {
            form_id: u32,
            full_off: u32,
            full_len: u32,
            dial_type: u8,
            info_count: u32,
        }
        let mut raw_topics: Vec<Option<RawTopic>> = (0..n_topics).map(|_| None).collect();
        for slot in raw_topics.iter_mut().take(n_topics) {
            let form_id = take_u32(&mut p)?;
            let _edid_off = take_u32(&mut p)?;
            let _edid_len = take_u32(&mut p)?;
            let full_off = take_u32(&mut p)?;
            let full_len = take_u32(&mut p)?;
            if p + 4 > buf.len() {
                return Err("DLG1 eof topic type");
            }
            let dial_type = buf[p];
            p += 4;
            let info_count = take_u32(&mut p)?;
            *slot = Some(RawTopic {
                form_id,
                full_off,
                full_len,
                dial_type,
                info_count,
            });
        }

        let n_infos = take_u32(&mut p)? as usize;
        if n_infos > DLG_SANITY_LIMIT {
            return Err("too many DLG1 infos");
        }
        self.infos = vec![InfoEntry::default(); n_infos];
        self.info_count = n_infos;

        struct RawInfo {
            form_id: u32,
            quest_id: u32,
            flags: u32,
            resp_start: u32,
            resp_count: u32,
            choice_start: u32,
            choice_count: u32,
            add_topic_start: u32,
            add_topic_count: u32,
            ctda_start: u32,
            ctda_count: u32,
            prompt_off: u32,
            prompt_len: u32,
            follow_start: u32,
            follow_count: u32,
        }
        let mut raw_infos: Vec<Option<RawInfo>> = (0..n_infos).map(|_| None).collect();
        for slot in raw_infos.iter_mut().take(n_infos) {
            let form_id = take_u32(&mut p)?;
            let _topic_fid = take_u32(&mut p)?;
            let quest_id = take_u32(&mut p)?;
            let flags = take_u32(&mut p)?;
            let resp_start = take_u32(&mut p)?;
            let resp_count = take_u32(&mut p)?;
            let choice_start = take_u32(&mut p)?;
            let choice_count = take_u32(&mut p)?;
            let add_topic_start = take_u32(&mut p)?;
            let add_topic_count = take_u32(&mut p)?;
            let ctda_start = take_u32(&mut p)?;
            let ctda_count = take_u32(&mut p)?;
            if p + 12 > buf.len() {
                return Err("DLG1 eof info script");
            }
            p += 12;
            let (prompt_off, prompt_len) = if ver >= 2 { (take_u32(&mut p)?, take_u32(&mut p)?) } else { (0, 0) };
            let (follow_start, follow_count) = if ver >= 3 { (take_u32(&mut p)?, take_u32(&mut p)?) } else { (0, 0) };
            *slot = Some(RawInfo {
                form_id,
                quest_id,
                flags,
                resp_start,
                resp_count,
                choice_start,
                choice_count,
                add_topic_start,
                add_topic_count,
                ctda_start,
                ctda_count,
                prompt_off,
                prompt_len,
                follow_start,
                follow_count,
            });
        }

        let n_resps = take_u32(&mut p)? as usize;
        if n_resps > DLG_SANITY_LIMIT {
            return Err("too many DLG1 responses");
        }
        self.responses = vec![ResponseEntry::default(); n_resps];
        self.response_count = n_resps;
        struct RawResp {
            emotion: u32,
            emotion_value: i32,
            txt_off: u32,
            txt_len: u32,
        }
        let mut raw_resps: Vec<Option<RawResp>> = (0..n_resps).map(|_| None).collect();
        for slot in raw_resps.iter_mut().take(n_resps) {
            let emotion = take_u32(&mut p)?;
            let emotion_value = i32::from_le_bytes(take_u32(&mut p)?.to_le_bytes());
            let txt_off = take_u32(&mut p)?;
            let txt_len = take_u32(&mut p)?;
            let _nam2 = take_u32(&mut p)?;
            let _nam3 = take_u32(&mut p)?;
            *slot = Some(RawResp {
                emotion,
                emotion_value,
                txt_off,
                txt_len,
            });
        }

        let n_refs = take_u32(&mut p)? as usize;
        if n_refs > DLG_SANITY_LIMIT {
            return Err("too many DLG1 refs");
        }
        self.refs = vec![0; n_refs];
        self.ref_count = n_refs;
        for i in 0..n_refs {
            self.refs[i] = take_u32(&mut p)?;
        }

        let n_ctda = take_u32(&mut p)? as usize;
        if n_ctda > DLG_SANITY_LIMIT {
            return Err("too many DLG1 ctda");
        }
        self.ctda = vec![[0u8; CTDA_SIZE]; n_ctda];
        self.ctda_count = n_ctda;
        for i in 0..n_ctda {
            if p + CTDA_SIZE > buf.len() {
                return Err("DLG1 eof ctda");
            }
            self.ctda[i].copy_from_slice(&buf[p..p + CTDA_SIZE]);
            p += CTDA_SIZE;
        }

        let str_len = take_u32(&mut p)? as usize;
        if p + str_len > buf.len() {
            return Err("DLG1 bad string blob");
        }
        let str_blob = &buf[p..p + str_len];
        self.text_len = str_len;
        self.text_buf = str_blob.to_vec();

        for (i, rr) in raw_resps.iter().take(n_resps).enumerate() {
            if let Some(r) = rr {
                let s = (r.txt_off as usize).min(str_len);
                let e = (s + r.txt_len as usize).min(str_len);
                self.responses[i] = ResponseEntry {
                    emotion: r.emotion,
                    emotion_value: r.emotion_value,
                    text_off: s as u32,
                    text_len: (e - s) as u32,
                };
            }
        }

        for (i, ri) in raw_infos.iter().take(n_infos).enumerate() {
            if let Some(info) = ri {
                self.infos[i] = InfoEntry {
                    form_id: info.form_id,
                    quest_form_id: info.quest_id,
                    // c-294: DLG1 stores the INFO DATA chunk as one LE word [type, next speaker, flags, flags2];
                    // the exe loads it at +0x23 and tests the flags at +0x25 (bit 0 Goodbye 00619df0, bit 2 Say
                    // Once 00619b20, bit 0x2 Random 00619410). INFO_FLAG_* are bits of that flags byte.
                    flags: (info.flags >> 16) & 0xffff,
                    resp_start: info.resp_start.min(n_resps as u32) as u32,
                    resp_count: info.resp_count.min(n_resps as u32) as u32,
                    choice_start: info.choice_start.min(n_refs as u32) as u32,
                    choice_count: info.choice_count.min(n_refs as u32) as u32,
                    add_topic_start: info.add_topic_start.min(n_refs as u32) as u32,
                    add_topic_count: info.add_topic_count.min(n_refs as u32) as u32,
                    ctda_start: info.ctda_start.min(n_ctda as u32) as u32,
                    ctda_count: info.ctda_count.min(n_ctda as u32) as u32,
                    prompt_off: info.prompt_off,
                    prompt_len: info.prompt_len,
                    follow_start: info.follow_start.min(n_refs as u32),
                    follow_count: info.follow_count.min(n_refs as u32),
                };
            }
        }

        let mut cursor_info = 0usize;
        for (i, rt) in raw_topics.iter().take(n_topics).enumerate() {
            if let Some(t) = rt {
                let s = (t.full_off as usize).min(str_len);
                let e = (s + t.full_len as usize).min(str_len);
                let ic = (t.info_count as usize).min(n_infos.saturating_sub(cursor_info));
                self.topics[i] = TopicEntry {
                    form_id: t.form_id,
                    text_off: s as u32,
                    text_len: (e - s) as u32,
                    dial_type: t.dial_type,
                    info_start: cursor_info as u32,
                    info_count: ic as u32,
                };
                cursor_info += ic;
            }
        }

        Ok(())
    }
}

pub struct DialogueSession {
    pub active: bool,
    pub ended: bool,
    pub active_topic_idx: Option<usize>,
    pub active_info_idx: Option<usize>,
    pub response_page: usize,
    pub available_topics: [usize; MAX_TOPICS],
    pub available_topic_count: usize,
    /// c-085: INFO index per menu slot (usize::MAX = none)
    pub menu_infos: [usize; MAX_TOPICS],
    pub choices: [u32; MAX_CHOICES],
    pub choice_count: usize,
    pub unlocked_topics: [u32; MAX_TOPICS],
    pub unlocked_topic_count: usize,
    pub said_infos: [u32; MAX_INFOS],
    pub said_info_count: usize,
    pub last_diag: EvalDiagnostics,
}

impl Default for DialogueSession {
    fn default() -> Self {
        Self::new()
    }
}

impl DialogueSession {
    pub const fn new() -> Self {
        Self {
            active: false,
            ended: false,
            active_topic_idx: None,
            active_info_idx: None,
            response_page: 0,
            available_topics: [0usize; MAX_TOPICS],
            available_topic_count: 0,
            menu_infos: [usize::MAX; MAX_TOPICS],
            choices: [0u32; MAX_CHOICES],
            choice_count: 0,
            unlocked_topics: [0u32; MAX_TOPICS],
            unlocked_topic_count: 0,
            said_infos: [0u32; MAX_INFOS],
            said_info_count: 0,
            last_diag: EvalDiagnostics {
                unknown_functions: 0,
                unknown_ops: 0,
                unknown_run_on: 0,
                unknown_flags: 0,
            },
        }
    }

    /// c-359: "say once" lives on the INFO in the exe (persists across conversations, saved with the game):
    /// a new session must carry the previous session's said list.
    pub fn carry_said_from(&mut self, previous: &DialogueSession) {
        for &id in &previous.said_infos[..previous.said_info_count] { self.record_info_said(id); }
    }

    pub fn was_info_said(&self, info_id: u32) -> bool {
        self.said_infos[..self.said_info_count].contains(&info_id)
    }

    fn record_info_said(&mut self, info_id: u32) {
        if !self.was_info_said(info_id) && self.said_info_count < MAX_INFOS {
            self.said_infos[self.said_info_count] = info_id;
            self.said_info_count += 1;
        }
    }

    fn info_eligible<W: World + ?Sized>(
        &mut self,
        table: &DialogueTable,
        info: &InfoEntry,
        world: &W,
        player_id: u32,
        target_id: u32,
    ) -> bool {
        if (info.flags & INFO_FLAG_SAY_ONCE) != 0 && self.was_info_said(info.form_id) {
            return false;
        }
        let c_start = info.ctda_start as usize;
        let c_end = (c_start + info.ctda_count as usize).min(table.ctda_count);
        eval_conditions(
            world,
            &table.ctda[c_start..c_end],
            table.npc_form_id,
            player_id,
            target_id,
            &mut self.last_diag,
        )
    }

    /// c-294: SayTo / Say (no dialogue menu): pick the topic's first eligible INFO for the
    /// speaker and mark it said. Returns the INFO index; the caller plays it and runs its result scripts.
    pub fn pick_say_info<W: World + ?Sized>(
        &mut self,
        table: &DialogueTable,
        world: &W,
        player_id: u32,
        speaker_id: u32,
        topic_form_id: u32,
    ) -> Option<usize> {
        let topic_idx = table.find_topic_index(topic_form_id)?;
        let info_idx = self.pick_info_in_topic(table, topic_idx, world, player_id, speaker_id)?;
        self.record_info_said(table.infos[info_idx].form_id);
        Some(info_idx)
    }

    fn pick_info_in_topic<W: World + ?Sized>(
        &mut self,
        table: &DialogueTable,
        topic_idx: usize,
        world: &W,
        player_id: u32,
        target_id: u32,
    ) -> Option<usize> {
        let topic = table.topics.get(topic_idx)?;
        let start = topic.info_start as usize;
        let end = (start + topic.info_count as usize).min(table.info_count);

        let mut random_candidates: [usize; 32] = [0; 32];
        let mut random_count = 0usize;

        for info_idx in start..end {
            let info = table.infos[info_idx];
            if self.info_eligible(table, &info, world, player_id, target_id) {
                if (info.flags & INFO_FLAG_RANDOM) != 0 && random_count < random_candidates.len() {
                    random_candidates[random_count] = info_idx;
                    random_count += 1;
                } else {
                    return Some(info_idx);
                }
            }
        }

        if random_count > 0 {
            let pct = world.random_percent().clamp(0.0, 99.999);
            let pick = ((pct / 100.0) * random_count as f32) as usize % random_count;
            return Some(random_candidates[pick]);
        }

        None
    }

    fn push_menu_topic(&mut self, t_idx: usize) {
        if self.available_topic_count >= MAX_TOPICS {
            return;
        }
        if !self.available_topics[..self.available_topic_count].contains(&t_idx) {
            self.available_topics[self.available_topic_count] = t_idx;
            self.available_topic_count += 1;
        }
    }

    pub fn refresh_menu<W: World + ?Sized>(
        &mut self,
        table: &DialogueTable,
        world: &W,
        player_id: u32,
        target_id: u32,
    ) {
        self.available_topic_count = 0;

        // 1. Explicit choices (TCLT) on the active INFO
        for i in 0..self.choice_count {
            if let Some(t_idx) = table.find_topic_index(self.choices[i]) {
                // c-166: a choice is offered only when one of its INFOs passes its conditions
                if self.pick_info_in_topic(table, t_idx, world, player_id, target_id).is_some() {
                    self.push_menu_topic(t_idx);
                }
            }
        }
        // c-166: when the spoken INFO has choices, the player answers with those choices only
        // (GECK "Choices"); the top-level/added topic list returns after a line without choices.
        if self.available_topic_count > 0 {
            return;
        }

        // 2. Topics unlocked via add_topics (NAME)
        for i in 0..self.unlocked_topic_count {
            if let Some(t_idx) = table.find_topic_index(self.unlocked_topics[i]) {
                let topic = &table.topics[t_idx];
                if topic.dial_type & 0x7F == DIAL_TYPE_TOPIC || topic.dial_type & 0x7F == DIAL_TYPE_SERVICE {
                    let has_info = self.pick_info_in_topic(table, t_idx, world, player_id, target_id).is_some();
                    if has_info {
                        self.push_menu_topic(t_idx);
                    }
                }
            }
        }

        // 3. Top-level topics (DIAL DATA flag 0x02, baked into bit 7 of dial_type — c-075) that have a passing INFO
        for t_idx in 0..table.topic_count {
            if table.topics[t_idx].dial_type & DIAL_TOP_LEVEL == 0 || table.topics[t_idx].form_id == GREETING_FID {
                continue;
            }
            if self.pick_info_in_topic(table, t_idx, world, player_id, target_id).is_some() {
                self.push_menu_topic(t_idx);
            }
        }
        // c-085: remember which INFO each menu slot would say, so the menu can show its prompt (RNAM)
        for slot in 0..self.available_topic_count {
            let t_idx = self.available_topics[slot];
            self.menu_infos[slot] = self.pick_info_in_topic(table, t_idx, world, player_id, target_id).unwrap_or(usize::MAX);
        }
    }

    /// c-085: the text the player clicks for menu slot `slot`: the chosen INFO's prompt (RNAM) if it has one,
    /// else the topic's name (as the original menu does).
    pub fn menu_label<'a>(&self, table: &'a DialogueTable, slot: usize) -> &'a str {
        let Some(&t_idx) = self.available_topics.get(slot) else { return "" };
        if let Some(info) = self.menu_infos.get(slot).and_then(|&i| table.infos.get(i)) {
            if info.prompt_len > 0 {
                let s = info.prompt_off as usize;
                let e = (s + info.prompt_len as usize).min(table.text_len);
                if let Ok(p) = core::str::from_utf8(&table.text_buf[s.min(e)..e]) { return p; }
            }
        }
        table.topic_label(&table.topics[t_idx])
    }

    pub fn start_conversation<W: World + ?Sized, H: DialogueHooks>(
        &mut self,
        table: &DialogueTable,
        world: &W,
        hooks: &mut H,
        player_id: u32,
        target_id: u32,
    ) -> bool {
        self.active = true;
        self.ended = false;
        self.active_topic_idx = None;
        self.active_info_idx = None;
        self.response_page = 0;
        self.choice_count = 0;
        self.available_topic_count = 0;
        self.last_diag = EvalDiagnostics::default();

        // c-075: the engine's GREETING topic (fixed form id 0xC8) opens every conversation
        if let Some(t_idx) = table.find_topic_index(GREETING_FID) {
            if let Some(info_idx) = self.pick_info_in_topic(table, t_idx, world, player_id, target_id) {
                self.apply_info(table, t_idx, info_idx, hooks);
                self.refresh_menu(table, world, player_id, target_id);
                return true;
            }
        }
        for t_idx in 0..table.topic_count {
            if table.topics[t_idx].dial_type & 0x7F == DIAL_TYPE_CONVERSATION {
                if let Some(info_idx) = self.pick_info_in_topic(table, t_idx, world, player_id, target_id) {
                    self.apply_info(table, t_idx, info_idx, hooks);
                    self.refresh_menu(table, world, player_id, target_id);
                    return true;
                }
            }
        }

        self.refresh_menu(table, world, player_id, target_id);
        self.available_topic_count > 0
    }

    /// Begin a conversation at a specific DIAL topic, as used by Dialogue
    /// packages and StartConversation. If that topic has no eligible INFO,
    /// preserve the ordinary GREETING/Conversation fallback behavior.
    pub fn start_conversation_with_topic<W: World + ?Sized, H: DialogueHooks>(
        &mut self,
        table: &DialogueTable,
        world: &W,
        hooks: &mut H,
        player_id: u32,
        target_id: u32,
        topic_form_id: u32,
    ) -> bool {
        self.active = true;
        self.ended = false;
        self.active_topic_idx = None;
        self.active_info_idx = None;
        self.response_page = 0;
        self.choice_count = 0;
        self.available_topic_count = 0;
        self.last_diag = EvalDiagnostics::default();

        if let Some(topic_idx) = table.find_topic_index(topic_form_id) {
            if let Some(info_idx) = self.pick_info_in_topic(table, topic_idx, world, player_id, target_id) {
                self.apply_info(table, topic_idx, info_idx, hooks);
                if self.active && !self.ended {
                    self.refresh_menu(table, world, player_id, target_id);
                }
                return true;
            }
        }

        self.start_conversation(table, world, hooks, player_id, target_id)
    }

    fn apply_info<H: DialogueHooks>(
        &mut self,
        table: &DialogueTable,
        topic_idx: usize,
        info_idx: usize,
        hooks: &mut H,
    ) {
        let info = table.infos[info_idx];
        self.active_topic_idx = Some(topic_idx);
        self.active_info_idx = Some(info_idx);
        self.response_page = 0;
        self.record_info_said(info.form_id);

        if (info.flags & INFO_FLAG_RUN_IMMEDIATELY) != 0 {
            hooks.on_info_said(info.form_id);
        } else {
            hooks.on_info_said(info.form_id);
        }

        self.choice_count = 0;
        let ch_s = info.choice_start as usize;
        let ch_e = (ch_s + info.choice_count as usize).min(table.ref_count);
        for &fid in &table.refs[ch_s..ch_e] {
            if self.choice_count < MAX_CHOICES {
                self.choices[self.choice_count] = fid;
                self.choice_count += 1;
            }
        }

        let at_s = info.add_topic_start as usize;
        let at_e = (at_s + info.add_topic_count as usize).min(table.ref_count);
        for &tid in &table.refs[at_s..at_e] {
            if !self.unlocked_topics[..self.unlocked_topic_count].contains(&tid)
                && self.unlocked_topic_count < MAX_TOPICS
            {
                self.unlocked_topics[self.unlocked_topic_count] = tid;
                self.unlocked_topic_count += 1;
                hooks.on_topic_added(tid);
            }
        }

        if (info.flags & INFO_FLAG_GOODBYE) != 0 {
            self.ended = true;
            self.active = false;
            self.available_topic_count = 0;
        }
    }

    /// c-359: DialogMenu (dialogmenu.cpp ~125): when the active INFO's responses are done and it is not a Goodbye,
    /// after its End result script, FindFollowupTopicInfo picks the first valid INFO of its TCFU list and it
    /// plays at once (no player choice). Returns true when a follow-up became the active INFO.
    pub fn follow_up<W: World + ?Sized, H: DialogueHooks>(
        &mut self,
        table: &DialogueTable,
        world: &W,
        hooks: &mut H,
        player_id: u32,
        target_id: u32,
    ) -> bool {
        let Some(cur) = self.active_info_idx else { return false };
        let info = table.infos[cur];
        if info.flags & INFO_FLAG_GOODBYE != 0 || info.follow_count == 0 { return false; }
        let s = info.follow_start as usize;
        let e = (s + info.follow_count as usize).min(table.ref_count);
        for &fid in &table.refs[s..e] {
            let Some(idx) = table.infos[..table.info_count].iter().position(|i| i.form_id == fid) else { continue };
            let Some(topic_idx) = table.topics[..table.topic_count].iter()
                .position(|t| (t.info_start as usize..(t.info_start + t.info_count) as usize).contains(&idx)) else { continue };
            let candidate = table.infos[idx];
            if !self.info_eligible(table, &candidate, world, player_id, target_id) { continue; }
            self.active = true;
            self.apply_info(table, topic_idx, idx, hooks);
            if self.active && !self.ended { self.refresh_menu(table, world, player_id, target_id); }
            return true;
        }
        false
    }

    pub fn select_topic_with_hooks<W: World + ?Sized, H: DialogueHooks>(
        &mut self,
        table: &DialogueTable,
        topic_idx: usize,
        world: &W,
        hooks: &mut H,
        player_id: u32,
        target_id: u32,
    ) -> bool {
        let Some(info_idx) = self.pick_info_in_topic(table, topic_idx, world, player_id, target_id) else {
            return false;
        };
        self.apply_info(table, topic_idx, info_idx, hooks);
        if self.active && !self.ended {
            self.refresh_menu(table, world, player_id, target_id);
        }
        true
    }

    pub fn select_topic<W: World + ?Sized>(
        &mut self,
        table: &DialogueTable,
        topic_idx: usize,
        world: &W,
        player_id: u32,
        target_id: u32,
    ) -> bool {
        let mut hooks = NoopHooks;
        self.select_topic_with_hooks(table, topic_idx, world, &mut hooks, player_id, target_id)
    }

    pub fn active_response<'a>(&self, table: &'a DialogueTable) -> Option<&'a ResponseEntry> {
        let info_idx = self.active_info_idx?;
        let info = table.infos.get(info_idx)?;
        if info.resp_count == 0 {
            return None;
        }
        let page = self.response_page.min(info.resp_count as usize - 1);
        table.responses.get(info.resp_start as usize + page)
    }

    pub fn active_response_count(&self, table: &DialogueTable) -> usize {
        self.active_info_idx
            .and_then(|idx| table.infos.get(idx))
            .map(|i| i.resp_count as usize)
            .unwrap_or(0)
    }

    pub fn next_page(&mut self, table: &DialogueTable) -> bool {
        let Some(info_idx) = self.active_info_idx else {
            return false;
        };
        let Some(info) = table.infos.get(info_idx) else {
            return false;
        };
        if (self.response_page + 1) < info.resp_count as usize {
            self.response_page += 1;
            true
        } else {
            false
        }
    }

    pub fn choose<W: World + ?Sized>(
        &mut self,
        table: &DialogueTable,
        choice_slot: usize,
        world: &W,
        player_id: u32,
        target_id: u32,
    ) -> bool {
        if choice_slot >= self.choice_count {
            return false;
        }
        let target_topic_fid = self.choices[choice_slot];
        if let Some(t_idx) = table.find_topic_index(target_topic_fid) {
            return self.select_topic(table, t_idx, world, player_id, target_id);
        }
        false
    }

    pub fn choose_menu_slot<W: World + ?Sized, H: DialogueHooks>(
        &mut self,
        table: &DialogueTable,
        menu_slot: usize,
        world: &W,
        hooks: &mut H,
        player_id: u32,
        target_id: u32,
    ) -> bool {
        if menu_slot >= self.available_topic_count {
            return false;
        }
        let t_idx = self.available_topics[menu_slot];
        self.select_topic_with_hooks(table, t_idx, world, hooks, player_id, target_id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct DummyWorld;
    impl World for DummyWorld {
        fn quest_stage(&self, _quest_id: u32) -> u8 {
            10
        }
        fn quest_var(&self, _quest_id: u32, _var_index: u32) -> f32 {
            0.0
        }
        fn actor_value(&self, _who: u32, _av_code: u32) -> f32 {
            5.0
        }
        fn item_count(&self, _who: u32, _item_id: u32) -> i32 {
            0
        }
        fn is_sex(&self, _who: u32) -> u8 {
            0
        }
        fn in_cell(&self, _who: u32, _cell_id: u32) -> bool {
            true
        }
        fn is_dead(&self, _who: u32) -> bool {
            false
        }
        fn is_in_faction(&self, _who: u32, _faction_id: u32) -> bool {
            false
        }
        fn random_percent(&self) -> f32 {
            50.0
        }
    }

    fn build_synthetic_dlg1() -> Vec<u8> {
        // 2 topics: T1 (form_id=0x100, type=1 GREETING, 1 info), T2 (form_id=0x200, type=0 TOPIC, 1 info with GOODBYE)
        let mut body = Vec::new();
        body.extend_from_slice(&0x104C0Cu32.to_le_bytes()); // npc_form_id
        body.extend_from_slice(&2u32.to_le_bytes()); // 2 topics

        let str_blob = b"GreetTopicChoiceTopicHi there.";
        // T1: id=0x100, edid 0..5 ("Greet"), full 5..10 ("Topic"), type=1, info_count=1
        body.extend_from_slice(&0x100u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&5u32.to_le_bytes());
        body.extend_from_slice(&5u32.to_le_bytes());
        body.extend_from_slice(&5u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());

        // T2: id=0x200, edid 10..16 ("Choice"), full 16..21 ("Topic"), type=0, info_count=1
        body.extend_from_slice(&0x200u32.to_le_bytes());
        body.extend_from_slice(&10u32.to_le_bytes());
        body.extend_from_slice(&6u32.to_le_bytes());
        body.extend_from_slice(&16u32.to_le_bytes());
        body.extend_from_slice(&5u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());

        // 2 infos
        body.extend_from_slice(&2u32.to_le_bytes());
        // I1: id=0x1001, topic=0x100, quest=0x104C1C, flags=0, resp 0..1, choice 0..1, add_topic 1..1, ctda 0..0
        body.extend_from_slice(&0x1001u32.to_le_bytes());
        body.extend_from_slice(&0x100u32.to_le_bytes());
        body.extend_from_slice(&0x104C1Cu32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&[0u8; 12]); // script summary

        // I2: id=0x1002, topic=0x200, quest=0x104C1C, flags=INFO_FLAG_GOODBYE (1), resp 1..1, choice 1..1, add_topic 1..1, ctda 0..0
        body.extend_from_slice(&0x1002u32.to_le_bytes());
        body.extend_from_slice(&0x200u32.to_le_bytes());
        body.extend_from_slice(&0x104C1Cu32.to_le_bytes());
        body.extend_from_slice(&(INFO_FLAG_GOODBYE << 16).to_le_bytes()); // c-294: DATA word [type, next, flags, flags2]
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&[0u8; 12]);

        // 1 response: emo=0, val=0, txt_off=21, txt_len=9 ("Hi there."), nam2=0, nam3=0
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0i32.to_le_bytes());
        body.extend_from_slice(&21u32.to_le_bytes());
        body.extend_from_slice(&9u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());
        body.extend_from_slice(&0u32.to_le_bytes());

        // 1 ref: choice -> 0x200
        body.extend_from_slice(&1u32.to_le_bytes());
        body.extend_from_slice(&0x200u32.to_le_bytes());

        // 0 ctda
        body.extend_from_slice(&0u32.to_le_bytes());

        // string blob
        body.extend_from_slice(&(str_blob.len() as u32).to_le_bytes());
        body.extend_from_slice(str_blob);

        let mut out = Vec::with_capacity(12 + body.len());
        out.extend_from_slice(DLG_MAGIC);
        out.extend_from_slice(&1u32.to_le_bytes()); // c-085: v1 layout (no prompts) — also proves v1 still loads
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn synthetic_dlg1_greeting_choice_and_goodbye() {
        let bytes = build_synthetic_dlg1();
        let mut table = DialogueTable::new();
        table.parse_dlg1(&bytes).expect("parse DLG1");
        assert_eq!(table.topic_count, 2);

        let world = DummyWorld;
        let mut hooks = NoopHooks;
        let mut sess = DialogueSession::new();
        assert!(sess.start_conversation(&table, &world, &mut hooks, 0x14, 0x104C0C));
        assert_eq!(sess.active_response(&table).map(|r| table.response_text(r)), Some("Hi there."));
        assert_eq!(sess.available_topic_count, 1);
        assert_eq!(table.topics[sess.available_topics[0]].form_id, 0x200);

        assert!(sess.choose_menu_slot(&table, 0, &world, &mut hooks, 0x14, 0x104C0C));
        assert!(sess.ended);
        assert!(!sess.active);
    }

    #[test]
    fn requested_topic_starts_directly_and_falls_back_when_no_info_is_eligible() {
        let bytes = build_synthetic_dlg1();
        let mut table = DialogueTable::new();
        table.parse_dlg1(&bytes).expect("parse DLG1");
        let world = DummyWorld;
        let mut hooks = NoopHooks;

        let mut requested = DialogueSession::new();
        assert!(requested.start_conversation_with_topic(&table, &world, &mut hooks, 0x14, 0x104C0C, 0x200));
        assert_eq!(requested.active_topic_idx, Some(1));
        assert_eq!(requested.active_info_idx, Some(1));

        table.topics[0].form_id = GREETING_FID;
        table.infos[1].flags |= INFO_FLAG_SAY_ONCE;
        let mut fallback = DialogueSession::new();
        fallback.record_info_said(0x1002);
        assert!(fallback.start_conversation_with_topic(&table, &world, &mut hooks, 0x14, 0x104C0C, 0x200));
        assert_eq!(fallback.active_topic_idx, Some(0));
        assert_eq!(fallback.active_info_idx, Some(0));
    }
}

