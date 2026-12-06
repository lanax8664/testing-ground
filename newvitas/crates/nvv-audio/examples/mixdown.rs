//! Decodes sound files and mixes them one after the other into a WAV file, timing the decode.
//! Usage: mixdown <out.wav> <file>...
use std::sync::Arc;

fn main() {
    let a: Vec<String> = std::env::args().collect();
    let mut m = nvv_audio::Mixer::new();
    let mut out = Vec::new();
    for (k, f) in a[2..].iter().enumerate() {
        let ext = f.rsplit('.').next().unwrap_or("wav").to_lowercase();
        let t = std::time::Instant::now();
        let s = nvv_audio::decode(std::fs::read(f).expect("read"), &ext).expect("decode");
        println!("{f}: {} Hz, {} ch, {:.2} s, decoded in {:.1} ms", s.rate, s.channels, s.seconds(), t.elapsed().as_secs_f32() * 1000.0);
        let id = m.play(Arc::new(s), 0.9, if k % 2 == 0 { -0.5 } else { 0.5 }, false);
        let mut buf = vec![0i16; 1024];
        while m.is_playing(id) {
            m.mix(&mut buf);
            out.extend_from_slice(&buf);
        }
    }
    std::fs::write(&a[1], nvv_audio::wav_bytes(&out)).expect("write");
    println!("{:.2} s mixed -> {}", out.len() as f32 / 2.0 / nvv_audio::RATE as f32, a[1]);
}
