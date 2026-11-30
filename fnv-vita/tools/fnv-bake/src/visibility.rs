use std::thread;
use std::time::Instant;

pub struct VisInput<'a> {
    pub tris: &'a [[[f32; 3]; 3]],
    pub see_through: &'a [bool],
    pub two_sided: &'a [bool],
    pub samples: &'a [[f32; 3]],
}
pub struct VisParams {
    pub face_res: u32,
    pub front_is_cw: bool,
}
pub struct VisResult {
    pub visible: Vec<bool>,
    pub seen_count: Vec<u32>,
    pub millis: u64,
}

#[derive(Clone, Copy)]
struct V3(f32, f32, f32);
impl V3 {
    fn from(a: [f32; 3]) -> Self { Self(a[0], a[1], a[2]) }
    fn arr(self) -> [f32; 3] { [self.0, self.1, self.2] }
    fn add(self, b: Self) -> Self { Self(self.0+b.0, self.1+b.1, self.2+b.2) }
    fn sub(self, b: Self) -> Self { Self(self.0-b.0, self.1-b.1, self.2-b.2) }
    fn mul(self, s: f32) -> Self { Self(self.0*s, self.1*s, self.2*s) }
    fn dot(self, b: Self) -> f32 { self.0*b.0+self.1*b.1+self.2*b.2 }
    fn cross(self, b: Self) -> Self {
        Self(self.1*b.2-self.2*b.1, self.2*b.0-self.0*b.2, self.0*b.1-self.1*b.0)
    }
    fn len(self) -> f32 { self.dot(self).sqrt() }
    fn norm(self) -> Self { let n=self.len(); if n>1.0e-20 {self.mul(1.0/n)} else {self} }
}
#[derive(Clone, Copy)]
struct P { x:f32, y:f32, z:f32 }
fn finite(v: V3) -> bool { v.0.is_finite() && v.1.is_finite() && v.2.is_finite() }

#[derive(Clone, Copy)]
struct Face { f:V3, r:V3, u:V3 }
const FACES: [Face;6] = [
    Face{f:V3(1.,0.,0.),r:V3(0.,1.,0.),u:V3(0.,0.,1.)},
    Face{f:V3(-1.,0.,0.),r:V3(0.,-1.,0.),u:V3(0.,0.,1.)},
    Face{f:V3(0.,1.,0.),r:V3(-1.,0.,0.),u:V3(0.,0.,1.)},
    Face{f:V3(0.,-1.,0.),r:V3(1.,0.,0.),u:V3(0.,0.,1.)},
    Face{f:V3(0.,0.,1.),r:V3(0.,1.,0.),u:V3(-1.,0.,0.)},
    Face{f:V3(0.,0.,-1.),r:V3(0.,1.,0.),u:V3(1.,0.,0.)},
];

fn edge(a:(f32,f32), b:(f32,f32), x:f32, y:f32)->f32 {
    (b.0-a.0)*(y-a.1)-(b.1-a.1)*(x-a.0)
}
fn top_left(a:(f32,f32),b:(f32,f32))->bool {
    let dx=b.0-a.0; let dy=b.1-a.1;
    dy < 0.0 || (dy == 0.0 && dx > 0.0)
}
fn clip_near(poly:&[V3], eye:V3, face:Face, near:f32)->Vec<V3> {
    let mut out=Vec::with_capacity(4);
    if poly.is_empty(){return out}
    let mut prev=*poly.last().unwrap();
    let mut dp=prev.sub(eye).dot(face.f)-near;
    for &cur in poly {
        let dc=cur.sub(eye).dot(face.f)-near;
        let pin=dp>=0.0; let cin=dc>=0.0;
        if pin != cin {
            let den=dp-dc;
            if den.abs()>1.0e-20 {
                let t=(dp/den).clamp(0.0,1.0);
                out.push(prev.add(cur.sub(prev).mul(t)));
            }
        }
        if cin { out.push(cur); }
        prev=cur; dp=dc;
    }
    out
}
fn project(v:V3, eye:V3, face:Face, res:f32)->P {
    let d=v.sub(eye);
    let z=d.dot(face.f);
    let x=d.dot(face.r);
    let y=d.dot(face.u);
    P{x:(x/z*0.5+0.5)*res, y:(0.5-y/z*0.5)*res, z}
}
fn sphere_in_face(tri:&[V3;3], eye:V3, f:Face, near:f32)->bool {
    let c=tri[0].add(tri[1]).add(tri[2]).mul(1.0/3.0);
    let rad=(tri[0].sub(c).len()).max(tri[1].sub(c).len()).max(tri[2].sub(c).len());
    let d=c.sub(eye); let z=d.dot(f.f);
    z+rad>=near && d.dot(f.r).abs()<=z+rad*1.4143 && d.dot(f.u).abs()<=z+rad*1.4143
}
fn raster(
    poly:&[V3], eye:V3, face:Face, res:usize,
    id:usize, small:bool,
    mut depth:Option<&mut [f32]>, mut ids:Option<&mut [u32]>,
    opaque_depth:&[f32], seen:&mut [bool],
) {
    if poly.len()<3{return}
    let p0=project(poly[0],eye,face,res as f32);
    for k in 1..poly.len()-1 {
        let mut p=[p0,project(poly[k],eye,face,res as f32),project(poly[k+1],eye,face,res as f32)];
        if !p.iter().all(|v|v.x.is_finite()&&v.y.is_finite()&&v.z.is_finite()){continue}
        let area=edge((p[0].x,p[0].y),(p[1].x,p[1].y),p[2].x,p[2].y);
        if area.abs()<1.0e-8{continue}
        if area<0.0 { p.swap(1,2); }
        let a=(p[0].x,p[0].y);let b=(p[1].x,p[1].y);let c=(p[2].x,p[2].y);
        let minx=a.0.min(b.0).min(c.0).floor().max(0.0) as usize;
        let miny=a.1.min(b.1).min(c.1).floor().max(0.0) as usize;
        let maxx=a.0.max(b.0).max(c.0).ceil().min(res as f32-1.0) as usize;
        let maxy=a.1.max(b.1).max(c.1).ceil().min(res as f32-1.0) as usize;
        if maxx<minx||maxy<miny{continue}
        let tl0=top_left(b,c);let tl1=top_left(c,a);let tl2=top_left(a,b);
        let mut covered=false;
        for y in miny..=maxy { for x in minx..=maxx {
            let sx=x as f32+0.5;let sy=y as f32+0.5;
            let e0=edge(b,c,sx,sy);let e1=edge(c,a,sx,sy);let e2=edge(a,b,sx,sy);
            if !(e0>0.0||(e0==0.0&&tl0))||!(e1>0.0||(e1==0.0&&tl1))||!(e2>0.0||(e2==0.0&&tl2)){continue}
            covered=true;
            let z=(e0*p[0].z+e1*p[1].z+e2*p[2].z)/area.abs();
            let at=y*res+x;
            if let Some(ref mut db)=depth {
                if z<db[at] { db[at]=z; if let Some(ref mut ib)=ids {ib[at]=id as u32+1;} }
            } else if z<=opaque_depth[at]+1.0e-4 { seen[id]=true; }
        }}
        let projected_area=area.abs()*0.5;
        if small && projected_area<1.0 && !covered {
            let cx=(p[0].x+p[1].x+p[2].x)/3.0;
            let cy=(p[0].y+p[1].y+p[2].y)/3.0;
            let x=cx.floor() as isize; let y=cy.floor() as isize;
            if x>=0 && y>=0 && x<res as isize && y<res as isize {
                let z=(p[0].z+p[1].z+p[2].z)/3.0;
                let at=y as usize*res+x as usize;
                if let Some(ref mut db)=depth {
                    if z<db[at] {
                        db[at]=z;
                        if let Some(ref mut ib)=ids {ib[at]=id as u32+1;}
                        seen[id]=true;
                    }
                } else if z<=opaque_depth[at]+1.0e-4 { seen[id]=true; }
            }
        }
    }
}
fn tri_front(tri:&[V3;3],eye:V3,two:bool,front_is_cw:bool)->bool {
    if two{return true}
    let n=tri[1].sub(tri[0]).cross(tri[2].sub(tri[0]));
    let toward=eye.sub(tri[0]).dot(n);
    if front_is_cw { toward < 0.0 } else { toward > 0.0 }
}
fn process_sample(inp:&VisInput<'_>, sample:[f32;3], res:usize, front_cw:bool)->Vec<u32> {
    let eye=V3::from(sample);
    let mut count=vec![0u32;inp.tris.len()];
    let mut was_seen=vec![false;inp.tris.len()];
    for face in FACES {
        let n=res*res;
        let mut depth=vec![f32::INFINITY;n];
        let mut ids=vec![0u32;n];
        // Opaque depth/ID pass.
        for (i,t) in inp.tris.iter().enumerate() {
            if inp.see_through.get(i).copied().unwrap_or(false){continue}
            let tri=[V3::from(t[0]),V3::from(t[1]),V3::from(t[2])];
            if !tri.iter().copied().all(finite)||!sphere_in_face(&tri,eye,face,2.0){continue}
            if !tri_front(&tri,eye,inp.two_sided.get(i).copied().unwrap_or(false),front_cw){continue}
            let poly=clip_near(&tri,eye,face,2.0);
            raster(&poly,eye,face,res,i,true,Some(&mut depth),Some(&mut ids),&[],&mut was_seen);
        }
        for v in ids { if v!=0 {was_seen[v as usize-1]=true;} }
        // Alpha-tested/blended pass: test against opaque depth, but never write depth.
        for (i,t) in inp.tris.iter().enumerate() {
            if !inp.see_through.get(i).copied().unwrap_or(false){continue}
            let tri=[V3::from(t[0]),V3::from(t[1]),V3::from(t[2])];
            if !tri.iter().copied().all(finite)||!sphere_in_face(&tri,eye,face,2.0){continue}
            if !tri_front(&tri,eye,inp.two_sided.get(i).copied().unwrap_or(false),front_cw){continue}
            let poly=clip_near(&tri,eye,face,2.0);
            raster(&poly,eye,face,res,i,true,None,None,&depth,&mut was_seen);
        }
    }
    for (i,v) in was_seen.into_iter().enumerate(){if v{count[i]=1;}}
    count
}

pub fn compute_visibility(inp:&VisInput<'_>,p:&VisParams)->VisResult {
    let start=Instant::now();
    let n=inp.tris.len();
    let res=(p.face_res.max(8).min(512)) as usize;
    let workers=thread::available_parallelism().map(|x|x.get()).unwrap_or(6).min(12).max(1);
    let mut totals=vec![0u32;n];
    if !inp.samples.is_empty() {
        let chunk=(inp.samples.len()+workers-1)/workers;
        thread::scope(|scope| {
            let mut joins=Vec::new();
            for samples in inp.samples.chunks(chunk.max(1)) {
                joins.push(scope.spawn(move || {
                    let mut local=vec![0u32;n];
                    for &s in samples {
                        let seen=process_sample(inp,s,res,p.front_is_cw);
                        for (a,b) in local.iter_mut().zip(seen){*a=a.saturating_add(b);}
                    }
                    local
                }));
            }
            for j in joins { if let Ok(v)=j.join(){for (a,b) in totals.iter_mut().zip(v){*a=a.saturating_add(b);}} }
        });
    }
    let visible=totals.iter().map(|&v|v!=0).collect();
    VisResult{visible,seen_count:totals,millis:start.elapsed().as_millis() as u64}
}

pub fn grid_samples(
    tri_aabb_min:[f32;3],tri_aabb_max:[f32;3],
    floor_tris:&[[[f32;3];3]],spacing:f32,eye_height:f32
)->Vec<[f32;3]> {
    if !spacing.is_finite()||spacing<=0.0||!eye_height.is_finite(){return Vec::new()}
    let mut out=Vec::new();
    let minx=tri_aabb_min[0].min(tri_aabb_max[0]);
    let maxx=tri_aabb_min[0].max(tri_aabb_max[0]);
    let miny=tri_aabb_min[1].min(tri_aabb_max[1]);
    let maxy=tri_aabb_min[1].max(tri_aabb_max[1]);
    let nx=((maxx-minx)/spacing).ceil().max(0.0) as usize;
    let ny=((maxy-miny)/spacing).ceil().max(0.0) as usize;
    if nx.saturating_mul(ny)>20_000_000{return Vec::new()}
    for t in floor_tris {
        let a=V3::from(t[0]);let b=V3::from(t[1]);let c=V3::from(t[2]);
        let n=b.sub(a).cross(c.sub(a));
        if !finite(a)||!finite(b)||!finite(c)||n.2<=1.0e-8{continue}
        let x0=a.0.min(b.0).min(c.0).max(minx);
        let x1=a.0.max(b.0).max(c.0).min(maxx);
        let y0=a.1.min(b.1).min(c.1).max(miny);
        let y1=a.1.max(b.1).max(c.1).min(maxy);
        if x1<x0||y1<y0{continue}
        let den=(b.1-c.1)*(a.0-c.0)+(c.0-b.0)*(a.1-c.1);
        if den.abs()<1.0e-12{continue}
        let ix0=((x0-minx)/spacing).floor().max(0.0) as usize;
        let ix1=((x1-minx)/spacing).ceil().min(nx as f32) as usize;
        let iy0=((y0-miny)/spacing).floor().max(0.0) as usize;
        let iy1=((y1-miny)/spacing).ceil().min(ny as f32) as usize;
        for iy in iy0..=iy1.min(ny) {for ix in ix0..=ix1.min(nx) {
            let x=minx+ix as f32*spacing;let y=miny+iy as f32*spacing;
            let u=((b.1-c.1)*(x-c.0)+(c.0-b.0)*(y-c.1))/den;
            let v=((c.1-a.1)*(x-c.0)+(a.0-c.0)*(y-c.1))/den;
            let w=1.0-u-v;
            if u>=-1.0e-5&&v>=-1.0e-5&&w>=-1.0e-5 {
                let z=u*a.2+v*b.2+w*c.2;
                out.push([x,y,z+eye_height]);
            }
        }}
    }
    out.sort_by(|a,b|a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])).then(a[2].total_cmp(&b[2])));
    out.dedup_by(|a,b|(a[0]-b[0]).abs()<1.0e-4&&(a[1]-b[1]).abs()<1.0e-4&&(a[2]-b[2]).abs()<1.0e-3);
    out
}

pub fn self_test()->Result<(),String> {
    // Build six quads, orient their triangles toward the room centre,
    // then add reversed duplicates to exercise one-sided backface rejection.
    let faces:[[[f32;3];4];6]=[
        [[-2.,-2.,-2.],[-2.,2.,-2.],[-2.,2.,2.],[-2.,-2.,2.]],
        [[2.,-2.,-2.],[2.,-2.,2.],[2.,2.,2.],[2.,2.,-2.]],
        [[-2.,-2.,-2.],[-2.,-2.,2.],[2.,-2.,2.],[2.,-2.,-2.]],
        [[-2.,2.,-2.],[2.,2.,-2.],[2.,2.,2.],[-2.,2.,2.]],
        [[-2.,-2.,-2.],[2.,-2.,-2.],[2.,2.,-2.],[-2.,2.,-2.]],
        [[-2.,-2.,2.],[-2.,2.,2.],[2.,2.,2.],[2.,-2.,2.]],
    ];
    let mut cube=Vec::with_capacity(24);
    for q in faces {
        for mut t in [[q[0],q[1],q[2]],[q[0],q[2],q[3]]] {
            let a=V3::from(t[0]);let b=V3::from(t[1]);let c=V3::from(t[2]);
            if b.sub(a).cross(c.sub(a)).dot(V3(0.,0.,0.).sub(a))<0.0 {t.swap(1,2);}
            cube.push(t);
        }
    }
    let inward=cube.clone();
    for t in inward { cube.push([t[0],t[2],t[1]]); }
    let st=vec![false;24];let one=vec![false;24];
    let input=VisInput{tris:&cube,see_through:&st,two_sided:&one,samples:&[[0.,0.,0.]]};
    // In this RH test fixture, inward-facing normals correspond to CCW-front.
    let result=compute_visibility(&input,&VisParams{face_res:32,front_is_cw:false});
    if result.visible[..12].iter().any(|&v|!v) || result.visible[12..].iter().any(|&v|v) {
        return Err("inside-box winding/culling test failed".into())
    }

    // Two opaque wall triangles at x=1; a smaller triangle at x=2 lies
    // directly behind them; an alpha triangle at x=0.5 lies in front.
    let scene:[[[f32;3];3];4]=[
        [[1.,-1.,-1.],[1.,1.,-1.],[1.,1.,1.]],
        [[1.,-1.,-1.],[1.,1.,1.],[1.,-1.,1.]],
        [[2.,-0.5,-0.5],[2.,0.5,-0.5],[2.,0.,0.5]],
        [[0.5,-0.25,-0.25],[0.5,0.25,-0.25],[0.5,0.,0.25]],
    ];
    let see=[false,false,false,true];let sides=[true;4];
    let input2=VisInput{tris:&scene,see_through:&see,two_sided:&sides,samples:&[[0.,0.,0.]]};
    let r2=compute_visibility(&input2,&VisParams{face_res:64,front_is_cw:true});
    if !r2.visible[0]||!r2.visible[1]||r2.visible[2]||!r2.visible[3] {
        return Err("wall occlusion / see-through test failed".into())
    }
    Ok(())
}
