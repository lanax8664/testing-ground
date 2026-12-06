//! One background read at a time from the lip pack. A finished read can only be used
//! for its own voice, even when dialogue changes while the memory card is busy.

use nvv_cooked::lips::{LipAnim, LipPack};
use std::path::Path;
use std::sync::{mpsc, Arc};

pub enum Clip {
    Pending,
    Missing,
    Ready(Arc<LipAnim>),
}

pub struct LipStream {
    pack: Option<Arc<LipPack>>,
    read: Option<(u64, mpsc::Receiver<Option<LipAnim>>)>,
    cached: Option<(u64, Option<Arc<LipAnim>>)>,
}

impl LipStream {
    pub fn open(cooked: &Path) -> Self {
        Self { pack: LipPack::open(cooked).map(Arc::new), read: None, cached: None }
    }

    pub fn count(&self) -> Option<usize> {
        self.pack.as_ref().map(|pack| pack.len())
    }

    pub fn poll(&mut self, key: Option<u64>, spawn: impl FnOnce(Box<dyn FnOnce() + Send>)) -> Clip {
        if let Some((active, rx)) = &self.read {
            let result = match rx.try_recv() {
                Ok(anim) => Some(anim.map(Arc::new)),
                Err(mpsc::TryRecvError::Disconnected) => Some(None),
                Err(mpsc::TryRecvError::Empty) => None,
            };
            if let Some(anim) = result {
                self.cached = Some((*active, anim));
                self.read = None;
            }
        }
        let (Some(key), Some(pack)) = (key, self.pack.as_ref()) else { return Clip::Missing };
        if let Some((_, result)) = self.cached.as_ref().filter(|(active, _)| *active == key) {
            return result.as_ref().map_or(Clip::Missing, |anim| Clip::Ready(anim.clone()));
        }
        if self.read.is_some() {
            return Clip::Pending;
        }
        let (tx, rx) = mpsc::channel();
        self.read = Some((key, rx));
        let pack = pack.clone();
        spawn(Box::new(move || { let _ = tx.send(pack.read(key)); }));
        Clip::Pending
    }
}

#[cfg(test)]
#[test]
fn changing_speaker_only_accepts_the_request_for_the_current_voice() {
    use nvv_cooked::lips::{write_pack, CHANNELS};

    let dir = std::env::temp_dir().join(format!("nvv-lip-stream-{}", std::process::id()));
    write_pack(&dir, vec![
        (1, LipAnim::encode(0, &[[0.0; CHANNELS]; 1])),
        (2, LipAnim::encode(0, &[[0.0; CHANNELS]; 2])),
    ]).unwrap();
    let mut stream = LipStream::open(&dir);
    let mut task = None;
    assert!(matches!(stream.poll(Some(1), |job| task = Some(job)), Clip::Pending));
    assert!(matches!(stream.poll(Some(2), |_| panic!("only one active read")), Clip::Pending));
    task.take().unwrap()();
    assert!(matches!(stream.poll(Some(2), |job| task = Some(job)), Clip::Pending));
    assert!(matches!(stream.poll(Some(1), |_| panic!("use cached voice")), Clip::Ready(a) if a.frames == 1));
    task.take().unwrap()();
    assert!(matches!(stream.poll(Some(2), |_| panic!("already read")), Clip::Ready(a) if a.frames == 2));
    assert!(matches!(stream.poll(Some(3), |job| task = Some(job)), Clip::Pending));
    task.take().unwrap()();
    assert!(matches!(stream.poll(Some(3), |_| panic!("missing voice is cached")), Clip::Missing));
    drop(stream);
    std::fs::remove_dir_all(dir).unwrap();
}
