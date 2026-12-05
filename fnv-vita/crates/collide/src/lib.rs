// (no_std dropped: both targets have std; f32 maths needs it)
extern crate alloc;

use alloc::vec::Vec;

#[derive(Clone, Copy, Debug)]
pub struct CollTri { pub v: [[f32; 3]; 3] }

#[derive(Clone, Debug)]
pub struct World {
    tris: Vec<CollTri>,
    cell: f32,
    origin: [f32; 2],
    w: u32,
    h: u32,
    starts: Vec<u32>,
    ids: Vec<u32>,
    /// v8: per-triangle AABB [minx,miny,minz,maxx,maxy,maxz] for cheap rejection (derived, not serialised)
    bb: Vec<[f32; 6]>,
}

/// c-036: one contact = (normal, penetration, [tri id, sphere sample, 0]).
pub type Contact = ([f32; 3], f32, [f32; 3]);
/// c-036: reusable per-mover buffers; create once, pass to `move_capsule_scratch` every frame.
#[derive(Default)]
pub struct Scratch { pub cand: Vec<u32>, pub contacts: Vec<Contact> }
// c-199: pre-sized so walking never allocates (real house walk peaks at 2048 candidates / 256 contacts)
impl Scratch { pub fn new() -> Self { Self { cand: Vec::with_capacity(4096), contacts: Vec::with_capacity(512) } } }

#[derive(Clone, Copy, Debug)]
pub struct Capsule { pub radius: f32, pub height: f32 }
#[derive(Clone, Copy, Debug)]
pub struct MoveParams { pub step_height: f32, pub max_slope_cos: f32, pub skin: f32 }
#[derive(Clone, Copy, Debug)]
pub struct MoveResult { pub pos: [f32; 3], pub on_ground: bool, pub hit_wall: bool }

const EPS: f32 = 1.0e-5;
const MAX_CELLS: usize = 4_000_000;
const MAX_TRIS: usize = 2_000_000;

fn finite(x: f32) -> bool { x.is_finite() }
fn vadd(a:[f32;3],b:[f32;3])->[f32;3]{[a[0]+b[0],a[1]+b[1],a[2]+b[2]]}
fn sub(a:[f32;3],b:[f32;3])->[f32;3]{[a[0]-b[0],a[1]-b[1],a[2]-b[2]]}
fn mul(a:[f32;3],s:f32)->[f32;3]{[a[0]*s,a[1]*s,a[2]*s]}
fn dot(a:[f32;3],b:[f32;3])->f32{a[0]*b[0]+a[1]*b[1]+a[2]*b[2]}
fn cross(a:[f32;3],b:[f32;3])->[f32;3]{[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]]}
fn len2(a:[f32;3])->f32{dot(a,a)}
fn norm(a:[f32;3])->[f32;3]{let l=len2(a).sqrt(); if l>EPS && finite(l){mul(a,1.0/l)}else{[0.0,0.0,1.0]}}
fn clamp(x:f32,a:f32,b:f32)->f32{x.max(a).min(b)}
fn valid_tri(t:&CollTri)->bool{
    for v in t.v { if !finite(v[0])||!finite(v[1])||!finite(v[2]) {return false;} }
    len2(cross(sub(t.v[1],t.v[0]),sub(t.v[2],t.v[0]))) > 1.0e-10
}
fn cell_coord(x:f32,o:f32,c:f32,max:u32)->u32{
    if max==0 {return 0;}
    clamp(((x-o)/c).floor(),0.0,(max-1) as f32) as u32
}
fn tri_xy_range(t:&CollTri,o:[f32;2],c:f32,w:u32,h:u32)->(u32,u32,u32,u32){
    let mut mn=[f32::INFINITY;2]; let mut mx=[f32::NEG_INFINITY;2];
    for v in t.v { mn[0]=mn[0].min(v[0]); mn[1]=mn[1].min(v[1]); mx[0]=mx[0].max(v[0]); mx[1]=mx[1].max(v[1]); }
    (cell_coord(mn[0],o[0],c,w),cell_coord(mn[1],o[1],c,h),
     cell_coord(mx[0],o[0],c,w),cell_coord(mx[1],o[1],c,h))
}
impl World {
    pub fn build(input:&[CollTri], cell:f32)->World {
        let c=if finite(cell)&&cell>0.01 {cell}else{64.0};
        let mut tris=Vec::new();
        let mut mn=[f32::INFINITY;2]; let mut mx=[f32::NEG_INFINITY;2];
        for t in input {
            if valid_tri(t) {
                for v in t.v {mn[0]=mn[0].min(v[0]);mn[1]=mn[1].min(v[1]);mx[0]=mx[0].max(v[0]);mx[1]=mx[1].max(v[1]);}
                tris.push(*t);
            }
        }
        if tris.is_empty() {
            return World{bb:aabbs(&tris),tris,cell:c,origin:[0.0,0.0],w:1,h:1,starts:alloc::vec![0,0],ids:Vec::new()};
        }
        let origin=[(mn[0]/c).floor()*c,(mn[1]/c).floor()*c];
        let w=(((mx[0]-origin[0])/c).floor() as u32).saturating_add(1).max(1);
        let h=(((mx[1]-origin[1])/c).floor() as u32).saturating_add(1).max(1);
        let cells=(w as usize).saturating_mul(h as usize);
        if cells>MAX_CELLS || tris.len()>MAX_TRIS {
            return World{bb:aabbs(&tris),tris,cell:c,origin,w:1,h:1,starts:alloc::vec![0,0],ids:Vec::new()};
        }
        let mut counts=alloc::vec![0u32;cells];
        for t in &tris {
            let (x0,y0,x1,y1)=tri_xy_range(t,origin,c,w,h);
            for y in y0..=y1 {for x in x0..=x1 {let k=(y*w+x) as usize;counts[k]=counts[k].saturating_add(1);}}
        }
        let mut starts=alloc::vec![0u32;cells+1];
        for i in 0..cells {starts[i+1]=starts[i].saturating_add(counts[i]);}
        let mut ids=alloc::vec![0u32;starts[cells] as usize];
        let mut cur=starts[..cells].to_vec();
        for (ti,t) in tris.iter().enumerate() {
            let (x0,y0,x1,y1)=tri_xy_range(t,origin,c,w,h);
            for y in y0..=y1 {for x in x0..=x1 {
                let k=(y*w+x) as usize; let at=cur[k] as usize;
                if at<ids.len(){ids[at]=ti as u32;cur[k]+=1;}
            }}
        }
        World{bb:aabbs(&tris),tris,cell:c,origin,w,h,starts,ids}
    }
    pub fn tri_count(&self)->usize{self.tris.len()}
    pub fn triangles(&self)->&[CollTri]{&self.tris} // c-199 (55-B2)
    /// Visit existing collision triangles overlapping a 3D AABB.
    /// `scratch` is caller-owned and reused; this does not copy the triangle
    /// array or construct another spatial index. The XY grid gathers a
    /// conservative candidate set, then the cached 3D AABBs reject extras.
    pub fn for_each_triangle_aabb(
        &self,
        min: [f32; 3],
        max: [f32; 3],
        scratch: &mut [u32],
        visit: &mut dyn FnMut([[f32; 3]; 3]) -> bool,
    ) {
        if min.iter().chain(max.iter()).any(|v| !finite(*v)) {
            return;
        }
        let lo = [min[0].min(max[0]), min[1].min(max[1]), min[2].min(max[2])];
        let hi = [min[0].max(max[0]), min[1].max(max[1]), min[2].max(max[2])];
        let overlaps = |bb: &[f32; 6]| {
            bb[0] <= hi[0] && bb[3] >= lo[0]
                && bb[1] <= hi[1] && bb[4] >= lo[1]
                && bb[2] <= hi[2] && bb[5] >= lo[2]
        };
        // A degenerate/oversized grid uses the same exact, allocation-free
        // fallback as an overflowing candidate scratch buffer below.
        if self.ids.is_empty() || self.w == 0 || self.h == 0 {
            for (id, triangle) in self.tris.iter().enumerate() {
                if self.bb.get(id).is_some_and(|bb| overlaps(bb)) && !visit(triangle.v) {
                    break;
                }
            }
            return;
        }
        let x0 = cell_coord(lo[0], self.origin[0], self.cell, self.w);
        let x1 = cell_coord(hi[0], self.origin[0], self.cell, self.w);
        let y0 = cell_coord(lo[1], self.origin[1], self.cell, self.h);
        let y1 = cell_coord(hi[1], self.origin[1], self.cell, self.h);
        let mut count = 0usize;
        let mut overflow = false;
        for cy in y0..=y1 {
            for cx in x0..=x1 {
                let k = (cy * self.w + cx) as usize;
                if k + 1 >= self.starts.len() { continue; }
                for q in self.starts[k] as usize..self.starts[k + 1] as usize {
                    if count < scratch.len() {
                        scratch[count] = self.ids[q];
                        count += 1;
                    } else {
                        overflow = true;
                    }
                }
            }
        }
        // Very large bodies may cover more grid references than the bounded
        // scratch can hold. Fall back to the authoritative triangle array.
        if overflow {
            for (id, triangle) in self.tris.iter().enumerate() {
                if self.bb.get(id).is_some_and(|bb| overlaps(bb)) && !visit(triangle.v) {
                    break;
                }
            }
            return;
        }
        scratch[..count].sort_unstable();
        let mut unique = 0usize;
        for read in 0..count {
            let id = scratch[read];
            if unique == 0 || scratch[unique - 1] != id {
                scratch[unique] = id;
                unique += 1;
            }
        }
        for &raw_id in &scratch[..unique] {
            let id = raw_id as usize;
            let Some(bb) = self.bb.get(id) else { continue };
            if !overlaps(bb) { continue; }
            let Some(triangle) = self.tris.get(id) else { continue };
            if !visit(triangle.v) { break; }
        }
    }
    pub fn to_bytes(&self)->Vec<u8>{
        let mut b=Vec::new();
        b.extend_from_slice(b"VCOL"); put_u32(&mut b,1); put_u32(&mut b,self.tris.len() as u32);
        put_f32(&mut b,self.cell);put_f32(&mut b,self.origin[0]);put_f32(&mut b,self.origin[1]);
        put_u32(&mut b,self.w);put_u32(&mut b,self.h);
        for t in &self.tris {for v in t.v {for x in v {put_f32(&mut b,x);}}}
        for x in &self.starts {put_u32(&mut b,*x);}
        for x in &self.ids {put_u32(&mut b,*x);}
        b
    }
    pub fn from_bytes(b:&[u8])->Result<World,&'static str>{
        let mut r=Reader{b,p:0};
        if r.take(4)?!=b"VCOL"{return Err("bad VCOL magic");}
        if r.u32()?!=1{return Err("unsupported VCOL version");}
        let nt=r.u32()? as usize;
        let cell=r.f32()?;let ox=r.f32()?;let oy=r.f32()?;
        let w=r.u32()?;let h=r.u32()?;
        if nt>MAX_TRIS||!finite(cell)||cell<=0.01||!finite(ox)||!finite(oy)||w==0||h==0{return Err("invalid VCOL header");}
        let nc=(w as usize).checked_mul(h as usize).ok_or("grid overflow")?;
        if nc>MAX_CELLS{return Err("grid too large");}
        let tri_bytes=nt.checked_mul(36).ok_or("triangle bytes overflow")?;
        let starts_bytes=(nc+1).checked_mul(4).ok_or("start bytes overflow")?;
        if r.p.checked_add(tri_bytes+starts_bytes).filter(|x|*x<=b.len()).is_none(){return Err("truncated VCOL");}
        let mut tris=Vec::with_capacity(nt);
        for _ in 0..nt {
            let mut v=[[0.0;3];3];
            for i in 0..3 {for j in 0..3 {v[i][j]=r.f32()?;}}
            let t=CollTri{v}; if !valid_tri(&t){return Err("invalid triangle");} tris.push(t);
        }
        let mut starts=Vec::with_capacity(nc+1);
        for _ in 0..=nc {starts.push(r.u32()?);}
        if starts[0]!=0{return Err("bad prefix start");}
        for i in 0..nc {if starts[i]>starts[i+1]{return Err("nonmonotonic prefix sums");}}
        let nids=*starts.last().unwrap_or(&0) as usize;
        if nids>MAX_CELLS.saturating_mul(64){return Err("cell index list too large");}
        if r.p.checked_add(nids.checked_mul(4).ok_or("index bytes overflow")?).filter(|x|*x==b.len()).is_none(){return Err("bad VCOL length");}
        let mut ids=Vec::with_capacity(nids);
        for _ in 0..nids {let id=r.u32()?;if id as usize>=nt{return Err("triangle index out of range");}ids.push(id);}
        Ok(World{bb:aabbs(&tris),tris,cell,origin:[ox,oy],w,h,starts,ids})
    }
    // c-036 (round 15, GPT-6 plan + Claude): candidates/contacts go into caller-owned `Scratch` → 0 allocations per
    // move once warmed up. Iteration order and maths are unchanged, so results are bit-identical to v19.
    fn candidates_into(&self, x:f32,y:f32,r:f32, out:&mut Vec<u32>){
        out.clear(); if self.w==0||self.h==0{return;}
        let x0=cell_coord(x-r,self.origin[0],self.cell,self.w);
        let x1=cell_coord(x+r,self.origin[0],self.cell,self.w);
        let y0=cell_coord(y-r,self.origin[1],self.cell,self.h);
        let y1=cell_coord(y+r,self.origin[1],self.cell,self.h);
        for cy in y0..=y1 {for cx in x0..=x1 {
            let k=(cy*self.w+cx) as usize;
            if k+1>=self.starts.len(){continue;}
            for q in self.starts[k] as usize..self.starts[k+1] as usize { out.push(self.ids[q]); }
        }}
        out.sort_unstable(); out.dedup(); // v7: was O(n²) `contains` dedupe → ~20 ms/move on the Vita
        // Oversized/failed grid fallback: still safe, but slower.
        if self.ids.is_empty()&&!self.tris.is_empty(){for i in 0..self.tris.len(){out.push(i as u32);}}
    }
    fn sphere_contacts(&self, pos:[f32;3], cap:&Capsule, skin:f32, cand:&[u32], contacts:&mut Vec<Contact>)->bool{
        contacts.clear();
        let radius=cap.radius.max(0.1);
        let h=cap.height.max(radius*2.0);
        let lo=pos[2]+radius;
        let hi=(pos[2]+h-radius).max(lo);
        let span=hi-lo;
        let n=((span/(radius*0.9)).ceil() as usize).max(1).min(16);
        let mut ground=false;
        // v8: candidates are gathered once per move by the caller; reject by the capsule AABB first (now inline: no temp Vec)
        let rr=radius+skin;
        let cb=[pos[0]-rr,pos[1]-rr,lo-rr,pos[0]+rr,pos[1]+rr,hi+rr];
        for s in 0..=n {
            let z=lo+span*(s as f32/n as f32);
            let center=[pos[0],pos[1],z];
            for &id in cand {
                let b=&self.bb[id as usize];
                if !(b[0]<=cb[3]&&b[3]>=cb[0]&&b[1]<=cb[4]&&b[4]>=cb[1]&&b[2]<=cb[5]&&b[5]>=cb[2]) {continue;}
                if b[2]>z+rr || b[5]<z-rr {continue;}
                let t=&self.tris[id as usize];
                let (q,d2)=closest_triangle(center,t.v);
                let d=d2.sqrt();
                if d<radius+skin {
                    let mut normal=if d>EPS {norm(sub(center,q))} else {norm(cross(sub(t.v[1],t.v[0]),sub(t.v[2],t.v[0])))};
                    if dot(normal,sub(center,q))<0.0 {normal=mul(normal,-1.0);}
                    let pen=radius+skin-d;
                    if normal[2]>0.1 {ground=true;}
                    contacts.push((normal,pen,[id as f32,s as f32,0.0]));
                }
            }
        }
        ground
    }
    fn resolve(&self, pos:&mut [f32;3],cap:&Capsule,p:&MoveParams,cand:&[u32],contacts:&mut Vec<Contact>)->(bool,bool){
        let mut ground=false;let mut wall=false;
        for _ in 0..8 {
            ground|=self.sphere_contacts(*pos,cap,p.skin.max(0.001),cand,contacts);
            if contacts.is_empty(){break;}
            // c-024: push out by the DEEPEST contact only, then re-test. Summing every sphere sample (up to 16 per capsule)
            // against the same wall pushed the player back many times the overlap = the visible "snap back" on the Vita.
            let mut best:Option<([f32;3],f32)>=None;
            for &(n,pen,_) in contacts.iter() {
                if pen>0.0 && finite(pen) {
                    if n[2]<p.max_slope_cos {wall=true;}
                    if n[2]>=p.max_slope_cos {ground=true;}
                    if best.map_or(true,|(_,b)| pen>b) {best=Some((n,pen));}
                }
            }
            let Some((n,pen))=best else {break};
            let push=pen.min(cap.radius.max(1.0)*0.75)+0.001;
            *pos=vadd(*pos,mul(n,push));
        }
        (ground,wall)
    }
    /// Allocating convenience wrapper (tools/tests). The game loop uses `move_capsule_scratch` with one long-lived Scratch.
    pub fn move_capsule(&self,cap:&Capsule,pos:[f32;3],delta:[f32;3],was_on_ground:bool,p:&MoveParams)->MoveResult{
        let mut s=Scratch::new(); self.move_capsule_scratch(cap,pos,delta,was_on_ground,p,&mut s)
    }
    pub fn move_capsule_scratch(&self,cap:&Capsule,mut pos:[f32;3],delta:[f32;3],was_on_ground:bool,p:&MoveParams,scratch:&mut Scratch)->MoveResult{
        let r=if finite(cap.radius)&&cap.radius>0.1{cap.radius}else{16.0};
        let h=if finite(cap.height)&&cap.height>=2.0*r{cap.height}else{72.0};
        let c=Capsule{radius:r,height:h};
        let d=if finite(delta[0])&&finite(delta[1])&&finite(delta[2]){delta}else{[0.0;3]};
        let skin=if finite(p.skin){p.skin.max(0.01)}else{0.5};
        let step=(r*0.5).max(0.5);
        let steps=((len2(d).sqrt()/step).ceil() as usize).max(1).min(512);
        let part=mul(d,1.0/steps as f32);
        let mut on_ground=false;let mut hit_wall=false;
        // v8: one candidate gather covering the whole move (was: one per resolve pass and sphere set)
        let reach=r+skin+len2(d).sqrt()*0.5+1.0; // XY reach only; height is handled by the AABB filter
        let Scratch{cand,contacts}=scratch;
        self.candidates_into(pos[0]+d[0]*0.5,pos[1]+d[1]*0.5,reach,cand);
        for _ in 0..steps {
            pos=vadd(pos,part);
            let (g,w)=self.resolve(&mut pos,&c,&MoveParams{skin,..*p},cand,contacts);
            on_ground|=g;hit_wall|=w;
        }
        if was_on_ground && p.step_height>0.0 && finite(p.step_height) {
            let (g,_)=self.resolve(&mut pos,&c,&MoveParams{skin,..*p},cand,contacts);
            on_ground|=g;
        }
        // c-024: ground probe — resting exactly on a floor leaves no penetration, so test 2×skin lower (not while rising)
        if !on_ground && d[2]<=0.0 {
            let probe=[pos[0],pos[1],pos[2]-skin*2.0];
            self.sphere_contacts(probe,&c,skin,cand,contacts);
            if contacts.iter().any(|(n,pen,_)| *pen>0.0 && n[2]>=p.max_slope_cos) {on_ground=true;}
        }
        MoveResult{pos,on_ground,hit_wall}
    }
    /// c-306: one capsule move against several worlds (the cell under the feet + resident neighbours):
    /// the original collides against every loaded cell, so objects owned by a neighbour cell (car and
    /// building wrecks across the border) block too. Same steps as `move_capsule_scratch`, each step
    /// resolved against every world in turn. `scratch` grows to one entry per world.
    pub fn move_capsule_multi(worlds:&[&World],cap:&Capsule,mut pos:[f32;3],delta:[f32;3],was_on_ground:bool,p:&MoveParams,scratch:&mut Vec<Scratch>)->MoveResult{
        if worlds.len()==1 { if scratch.is_empty(){scratch.push(Scratch::new());} return worlds[0].move_capsule_scratch(cap,pos,delta,was_on_ground,p,&mut scratch[0]); }
        let r=if finite(cap.radius)&&cap.radius>0.1{cap.radius}else{16.0};
        let h=if finite(cap.height)&&cap.height>=2.0*r{cap.height}else{72.0};
        let c=Capsule{radius:r,height:h};
        let d=if finite(delta[0])&&finite(delta[1])&&finite(delta[2]){delta}else{[0.0;3]};
        let skin=if finite(p.skin){p.skin.max(0.01)}else{0.5};
        let mp=MoveParams{skin,..*p};
        let step=(r*0.5).max(0.5);
        let steps=((len2(d).sqrt()/step).ceil() as usize).max(1).min(512);
        let part=mul(d,1.0/steps as f32);
        let mut on_ground=false;let mut hit_wall=false;
        let reach=r+skin+len2(d).sqrt()*0.5+1.0;
        while scratch.len()<worlds.len(){scratch.push(Scratch::new());}
        for (w,s) in worlds.iter().zip(scratch.iter_mut()){ w.candidates_into(pos[0]+d[0]*0.5,pos[1]+d[1]*0.5,reach,&mut s.cand); }
        for _ in 0..steps {
            pos=vadd(pos,part);
            for (w,s) in worlds.iter().zip(scratch.iter_mut()){
                if s.cand.is_empty(){continue;}
                let (g,wl)=w.resolve(&mut pos,&c,&mp,&s.cand,&mut s.contacts); on_ground|=g;hit_wall|=wl;
            }
        }
        if was_on_ground && p.step_height>0.0 && finite(p.step_height) {
            for (w,s) in worlds.iter().zip(scratch.iter_mut()){
                if s.cand.is_empty(){continue;}
                let (g,_)=w.resolve(&mut pos,&c,&mp,&s.cand,&mut s.contacts); on_ground|=g;
            }
        }
        if !on_ground && d[2]<=0.0 {
            let probe=[pos[0],pos[1],pos[2]-skin*2.0];
            for (w,s) in worlds.iter().zip(scratch.iter_mut()){
                if s.cand.is_empty(){continue;}
                w.sphere_contacts(probe,&c,skin,&s.cand,&mut s.contacts);
                if s.contacts.iter().any(|(n,pen,_)| *pen>0.0 && n[2]>=p.max_slope_cos) {on_ground=true;break;}
            }
        }
        MoveResult{pos,on_ground,hit_wall}
    }
    pub fn raycast(&self,from:[f32;3],dir:[f32;3],max_t:f32)->Option<(f32,[f32;3])>{
        if !finite(max_t)||max_t<0.0{return None;}
        let d=norm(dir);let mut best=max_t;let mut hit=None;
        let mut cand=Vec::new(); self.candidates_into(from[0],from[1],max_t,&mut cand);
        for id in cand {
            let t=&self.tris[id as usize];
            if let Some((dist,n))=ray_tri(from,d,t.v) {if dist>=0.0&&dist<best{best=dist;hit=Some((dist,n));}}
        }
        hit
    }
    /// True when a collision triangle crosses the open segment `(from, to)`.
    /// Uses the existing XY grid and 3D triangle AABBs; the bounded scratch
    /// buffer is stack-owned and overflow falls back to the full triangle
    /// list in `for_each_triangle_aabb`, so this query never misses on overflow.
    /// Intersections within 0.5 units of `to` are ignored so a target whose
    /// marker lies on its own collision surface does not occlude itself.
    pub fn segment_occluded(&self, from: [f32; 3], to: [f32; 3]) -> bool {
        if from.iter().chain(to.iter()).any(|v| !finite(*v)) {
            return false;
        }
        let delta = sub(to, from);
        let length = len2(delta).sqrt();
        if !finite(length) || length <= EPS + 0.5 {
            return false;
        }
        let direction = mul(delta, 1.0 / length);
        let min = [
            from[0].min(to[0]),
            from[1].min(to[1]),
            from[2].min(to[2]),
        ];
        let max = [
            from[0].max(to[0]),
            from[1].max(to[1]),
            from[2].max(to[2]),
        ];
        let mut scratch = [0u32; 1024];
        let mut blocked = false;
        self.for_each_triangle_aabb(min, max, &mut scratch, &mut |triangle| {
            if let Some((distance, _)) = ray_tri(from, direction, triangle) {
                if distance > EPS && distance < length - 0.5 {
                    blocked = true;
                    return false;
                }
            }
            true
        });
        blocked
    }
}
fn closest_triangle(p:[f32;3],v:[[f32;3];3])->([f32;3],f32){
    let a=v[0];let b=v[1];let c=v[2];let ab=sub(b,a);let ac=sub(c,a);let ap=sub(p,a);
    let d1=dot(ab,ap);let d2=dot(ac,ap);
    let q=if d1<=0.0&&d2<=0.0 {a} else {
        let bp=sub(p,b);let d3=dot(ab,bp);let d4=dot(ac,bp);
        if d3>=0.0&&d4<=d3 {b} else {
            let vc=d1*d4-d3*d2;
            if vc<=0.0&&d1>=0.0&&d3<=0.0 {vadd(a,mul(ab,d1/(d1-d3)))} else {
                let cp=sub(p,c);let d5=dot(ab,cp);let d6=dot(ac,cp);
                if d6>=0.0&&d5<=d6 {c} else {
                    let vb=d5*d2-d1*d6;
                    if vb<=0.0&&d2>=0.0&&d6<=0.0 {vadd(a,mul(ac,d2/(d2-d6)))} else {
                        let va=d3*d6-d5*d4;
                        if va<=0.0&&(d4-d3)>=0.0&&(d5-d6)>=0.0 {
                            vadd(b,mul(sub(c,b),(d4-d3)/((d4-d3)+(d5-d6))))
                        } else {
                            let denom=1.0/(va+vb+vc);
                            vadd(a,vadd(mul(ab,vb*denom),mul(ac,vc*denom)))
                        }
                    }
                }
            }
        }
    };
    (q,len2(sub(p,q)))
}
fn ray_tri(o:[f32;3],d:[f32;3],v:[[f32;3];3])->Option<(f32,[f32;3])>{
    let e1=sub(v[1],v[0]);let e2=sub(v[2],v[0]);let h=cross(d,e2);let a=dot(e1,h);
    if a.abs()<EPS{return None;}let f=1.0/a;let s=sub(o,v[0]);let u=f*dot(s,h);
    if u<0.0||u>1.0{return None;}let q=cross(s,e1);let vv=f*dot(d,q);
    if vv<0.0||u+vv>1.0{return None;}let t=f*dot(e2,q);
    if t<0.0{return None;}let mut n=norm(cross(e1,e2));if dot(n,d)>0.0{n=mul(n,-1.0);}Some((t,n))
}
fn put_u32(b:&mut Vec<u8>,v:u32){b.extend_from_slice(&v.to_le_bytes());}
fn put_f32(b:&mut Vec<u8>,v:f32){put_u32(b,v.to_bits());}
struct Reader<'a>{b:&'a [u8],p:usize}
impl<'a> Reader<'a>{
    fn take(&mut self,n:usize)->Result<&'a [u8],&'static str>{
        let e=self.p.checked_add(n).ok_or("offset overflow")?;
        if e>self.b.len(){return Err("truncated VCOL");}
        let s=&self.b[self.p..e];self.p=e;Ok(s)
    }
    fn u32(&mut self)->Result<u32,&'static str>{let s=self.take(4)?;Ok(u32::from_le_bytes([s[0],s[1],s[2],s[3]]))}
    fn f32(&mut self)->Result<f32,&'static str>{let x=f32::from_bits(self.u32()?);if !finite(x){return Err("non-finite float");}Ok(x)}
}
pub fn self_test()->Result<(),&'static str>{
    let floor=CollTri{v:[[-100.0,-100.0,0.0],[100.0,-100.0,0.0],[100.0,100.0,0.0]]};
    let floor2=CollTri{v:[[-100.0,-100.0,0.0],[100.0,100.0,0.0],[-100.0,100.0,0.0]]};
    let wall=CollTri{v:[[20.0,-100.0,0.0],[20.0,100.0,0.0],[20.0,100.0,100.0]]};
    let wall2=CollTri{v:[[20.0,-100.0,0.0],[20.0,100.0,100.0],[20.0,-100.0,100.0]]};
    let w=World::build(&[floor,floor2,wall,wall2],64.0);
    if w.tri_count()!=4{return Err("triangle build");}
    let bytes=w.to_bytes();let w2=World::from_bytes(&bytes)?;
    if w2.tri_count()!=4{return Err("round trip count");}
    let cap=Capsule{radius:4.0,height:16.0};
    let p=MoveParams{step_height:12.0,max_slope_cos:0.7,skin:0.25};
    let m=w.move_capsule(&cap,[0.0,0.0,0.0],[30.0,0.0,0.0],true,&p);
    if m.pos[0]>18.0{return Err("wall collision");}
    let r=w.raycast([0.0,0.0,5.0],[1.0,0.0,0.0],50.0);
    if r.is_none(){return Err("raycast wall");}
    Ok(())
}

/// v8: bounding boxes for the cheap pre-rejection in `sphere_contacts`.
fn aabbs(tris: &[CollTri]) -> Vec<[f32; 6]> {
    tris.iter().map(|t| {
        let mut b = [f32::MAX, f32::MAX, f32::MAX, f32::MIN, f32::MIN, f32::MIN];
        for v in &t.v { for k in 0..3 { b[k] = b[k].min(v[k]); b[k + 3] = b[k + 3].max(v[k]); } }
        b
    }).collect()
}

#[cfg(test)]
mod segment_occlusion_tests {
    use super::{CollTri, World};

    fn wall() -> [CollTri; 2] {
        [
            CollTri { v: [[5.0, -5.0, 0.0], [5.0, 5.0, 0.0], [5.0, 5.0, 10.0]] },
            CollTri { v: [[5.0, -5.0, 0.0], [5.0, 5.0, 10.0], [5.0, -5.0, 10.0]] },
        ]
    }

    #[test]
    fn wall_between_camera_and_target_blocks_segment() {
        let world = World::build(&wall(), 8.0);
        assert!(world.segment_occluded([0.0, 0.0, 5.0], [10.0, 0.0, 5.0]));
    }

    #[test]
    fn clear_segment_is_not_occluded() {
        let world = World::build(&wall(), 8.0);
        assert!(!world.segment_occluded([0.0, 8.0, 5.0], [10.0, 8.0, 5.0]));

        let empty = World::build(&[], 8.0);
        assert!(!empty.segment_occluded([0.0, 0.0, 5.0], [10.0, 0.0, 5.0]));
    }

    #[test]
    fn intersection_only_at_target_endpoint_does_not_block() {
        let world = World::build(&wall(), 8.0);
        assert!(!world.segment_occluded([0.0, 0.0, 5.0], [5.0, 0.0, 5.0]));
    }
}
