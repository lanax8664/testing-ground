pub const MAX_QUESTS: usize = 32;
pub const MAX_STAGES_PER_QUEST: usize = 32;
pub const MAX_OBJECTIVES_PER_QUEST: usize = 64; // c-209: real data has a quest with 35 objectives (00129D14)
pub const MAX_QUEST_VARS: usize = 16;

pub const QST_MAGIC: &[u8; 4] = b"QST1";
pub const QST_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default)]
pub struct ObjectiveState {
    pub objective_id: u32,
    pub displayed: bool,
    pub completed: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct QuestState {
    pub quest_id: u32,
    pub active: bool,
    pub completed: bool,
    pub current_stage: u16,
    pub reached_stages: [u16; MAX_STAGES_PER_QUEST],
    pub reached_stage_count: usize,
    pub objectives: [ObjectiveState; MAX_OBJECTIVES_PER_QUEST],
    pub objective_count: usize,
    pub vars: [f32; MAX_QUEST_VARS],
}

impl Default for QuestState { fn default() -> Self { Self::new(0) } } // c-209: arrays > 32 have no derived Default

impl QuestState {
    pub const fn new(quest_id: u32) -> Self {
        Self {
            quest_id,
            active: false,
            completed: false,
            current_stage: 0,
            reached_stages: [0u16; MAX_STAGES_PER_QUEST],
            reached_stage_count: 0,
            objectives: [ObjectiveState {
                objective_id: 0,
                displayed: false,
                completed: false,
            }; MAX_OBJECTIVES_PER_QUEST],
            objective_count: 0,
            vars: [0.0; MAX_QUEST_VARS],
        }
    }

    pub fn set_stage(&mut self, stage: u16) {
        self.active = true;
        if stage > self.current_stage {
            self.current_stage = stage;
        }
        if !self.reached_stages[..self.reached_stage_count].contains(&stage)
            && self.reached_stage_count < MAX_STAGES_PER_QUEST
        {
            self.reached_stages[self.reached_stage_count] = stage;
            self.reached_stage_count += 1;
        }
    }

    pub fn stage_reached(&self, stage: u16) -> bool {
        self.reached_stages[..self.reached_stage_count].contains(&stage)
    }

    pub fn set_objective_displayed(&mut self, obj_id: u32, shown: bool) {
        for i in 0..self.objective_count {
            if self.objectives[i].objective_id == obj_id {
                self.objectives[i].displayed = shown;
                return;
            }
        }
        if self.objective_count < MAX_OBJECTIVES_PER_QUEST {
            let idx = self.objective_count;
            self.objectives[idx] = ObjectiveState {
                objective_id: obj_id,
                displayed: shown,
                completed: false,
            };
            self.objective_count += 1;
        }
    }

    pub fn set_objective_completed(&mut self, obj_id: u32, done: bool) {
        for i in 0..self.objective_count {
            if self.objectives[i].objective_id == obj_id {
                self.objectives[i].completed = done;
                if done {
                    self.objectives[i].displayed = true;
                }
                return;
            }
        }
        if self.objective_count < MAX_OBJECTIVES_PER_QUEST {
            let idx = self.objective_count;
            self.objectives[idx] = ObjectiveState {
                objective_id: obj_id,
                displayed: done,
                completed: done,
            };
            self.objective_count += 1;
        }
    }

    pub fn set_var(&mut self, idx: usize, val: f32) -> bool {
        if idx >= MAX_QUEST_VARS {
            return false;
        }
        self.vars[idx] = val;
        true
    }

    pub fn get_var(&self, idx: usize) -> f32 {
        if idx >= MAX_QUEST_VARS {
            return 0.0;
        }
        self.vars[idx]
    }
}

pub struct QuestLog {
    pub quests: Vec<QuestState>,
    pub count: usize,
    /// ForceActiveQuest / pip-boy active quest (0 = none). c-103
    pub active_quest: u32,
}

impl Default for QuestLog {
    fn default() -> Self {
        Self::new()
    }
}

impl QuestLog {
    pub fn new() -> Self {
        Self::with_capacity(MAX_QUESTS)
    }

    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            quests: vec![QuestState::new(0); capacity],
            count: 0,
            active_quest: 0,
        }
    }

    pub fn get_or_create(&mut self, quest_id: u32) -> Option<&mut QuestState> {
        for i in 0..self.count {
            if self.quests[i].quest_id == quest_id {
                return Some(&mut self.quests[i]);
            }
        }
        if self.count >= self.quests.len() {
            return None;
        }
        let idx = self.count;
        self.quests[idx] = QuestState::new(quest_id);
        self.count += 1;
        Some(&mut self.quests[idx])
    }

    pub fn get(&self, quest_id: u32) -> Option<&QuestState> {
        self.quests[..self.count]
            .iter()
            .find(|q| q.quest_id == quest_id)
    }

    pub fn set_stage(&mut self, quest_id: u32, stage: u16) -> bool {
        if let Some(q) = self.get_or_create(quest_id) {
            q.set_stage(stage);
            true
        } else {
            false
        }
    }

    pub fn get_stage(&self, quest_id: u32) -> u16 {
        self.get(quest_id).map(|q| q.current_stage).unwrap_or(0)
    }

    pub fn set_completed(&mut self, quest_id: u32, done: bool) -> bool {
        if let Some(q) = self.get_or_create(quest_id) {
            q.completed = done;
            true
        } else {
            false
        }
    }

    pub fn load_qst1(&mut self, bytes: &[u8]) -> Result<(), &'static str> {
        if bytes.len() < 12 || &bytes[0..4] != QST_MAGIC {
            return Err("bad QST1 magic");
        }
        let ver = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
        if ver != QST_VERSION {
            return Err("bad QST1 version");
        }
        let body_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
        if 12 + body_len > bytes.len() {
            return Err("truncated QST1 body");
        }
        let buf = &bytes[12..12 + body_len];
        if buf.len() < 4 {
            return Err("QST1 missing quest count");
        }
        let n_quests = u32::from_le_bytes([buf[0], buf[1], buf[2], buf[3]]) as usize;
        let mut p = 4usize;
        self.count = 0;

        for _ in 0..n_quests {
            if p + 36 > buf.len() {
                return Err("QST1 truncated quest record");
            }
            let q_fid = u32::from_le_bytes([buf[p], buf[p + 1], buf[p + 2], buf[p + 3]]);
            // skip 4 string offsets/lens (16 bytes) + st_start/st_cnt/obj_start/obj_cnt (16 bytes)
            p += 36;
            if self.count < self.quests.len() {
                self.quests[self.count] = QuestState::new(q_fid);
                self.count += 1;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod capacity_tests {
    use super::QuestLog;

    #[test]
    fn whole_game_capacity_registers_and_retrieves_436_quests() {
        let mut log = QuestLog::with_capacity(436);

        for index in 0..436u32 {
            let quest_id = 0x0100_0000 + index;
            assert!(log.set_stage(quest_id, index as u16));
        }

        assert_eq!(log.count, 436);
        assert_eq!(log.get(0x0100_0020).map(|quest| quest.current_stage), Some(32));
        assert_eq!(log.get(0x0100_01b3).map(|quest| quest.current_stage), Some(435));
    }

    #[test]
    fn default_capacity_remains_32_quests() {
        let mut log = QuestLog::new();
        for index in 0..32u32 {
            assert!(log.set_stage(0x0200_0000 + index, index as u16));
        }
        assert!(!log.set_stage(0x0200_0020, 32));
        assert_eq!(log.count, 32);
    }
}

