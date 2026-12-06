//! LRU cache of decompressed records with a byte budget. Eviction drops the oldest quarter
//! of entries at once, so its cost is spread over many inserts.

use crate::RecordData;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, Default)]
pub struct CacheStats {
    pub entries: usize,
    pub bytes: usize,
    pub budget: usize,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
}

pub struct Lru {
    map: HashMap<u32, (Arc<RecordData>, u64)>,
    tick: u64,
    stats: CacheStats,
}

fn cost(r: &RecordData) -> usize {
    r.payload.len() + std::mem::size_of::<RecordData>() + 16
}

impl Lru {
    pub fn new(budget: usize) -> Lru {
        Lru { map: HashMap::new(), tick: 0, stats: CacheStats { budget, ..Default::default() } }
    }

    pub fn get(&mut self, id: u32) -> Option<Arc<RecordData>> {
        self.tick += 1;
        match self.map.get_mut(&id) {
            Some((data, used)) => {
                *used = self.tick;
                self.stats.hits += 1;
                Some(data.clone())
            }
            None => {
                self.stats.misses += 1;
                None
            }
        }
    }

    pub fn insert(&mut self, id: u32, data: Arc<RecordData>) {
        self.tick += 1;
        self.stats.bytes += cost(&data);
        if let Some((old, _)) = self.map.insert(id, (data, self.tick)) {
            self.stats.bytes -= cost(&old);
        }
        if self.stats.bytes > self.stats.budget {
            self.evict(self.stats.budget * 3 / 4);
        }
    }

    fn evict(&mut self, target: usize) {
        let mut by_age: Vec<(u64, u32)> = self.map.iter().map(|(&id, (_, used))| (*used, id)).collect();
        by_age.sort_unstable();
        for (_, id) in by_age {
            if self.stats.bytes <= target {
                break;
            }
            if let Some((data, _)) = self.map.remove(&id) {
                self.stats.bytes -= cost(&data);
                self.stats.evictions += 1;
            }
        }
    }

    pub fn stats(&self) -> CacheStats {
        CacheStats { entries: self.map.len(), ..self.stats }
    }
}
