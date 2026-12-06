//! How far each bone of a cooked clip moves: clip_info <cooked dir> <clip> <skeleton>
fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let dir = std::path::Path::new(&a[0]).join("actors");
    let clip = nvv_cooked::actors::AnimFile::from_bytes(&std::fs::read(dir.join("anims").join(&a[1])).unwrap()).unwrap();
    let sk = nvv_cooked::actors::SkeletonFile::from_bytes(&std::fs::read(dir.join("skeletons").join(&a[2])).unwrap()).unwrap();
    println!("{} frames at {} fps, {} bones", clip.frames.len(), clip.fps, clip.bones.len());
    for (k, &b) in clip.bones.iter().enumerate() {
        let first = clip.frames[0][k].t;
        let last = clip.frames[clip.frames.len() - 1][k].t;
        let far = clip.frames.iter().map(|f| ((f[k].t[0] - first[0]).powi(2) + (f[k].t[1] - first[1]).powi(2) + (f[k].t[2] - first[2]).powi(2)).sqrt()).fold(0f32, f32::max);
        if far > 1.0 {
            println!("{:<24} parent {:?} first {:?} last {:?} moves up to {far:.0}", sk.bones[b as usize].name, sk.bones[b as usize].parent, first.map(|x| x.round()), last.map(|x| x.round()));
        }
    }
}
