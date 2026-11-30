//! fnv-inventory: PC-side inventory of a cell / all NIFs / all DDS for the Vita bake design.
use esm::{flags, FormId, FourCC, Plugin};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

macro_rules! w {
    ($s:expr, $($a:tt)*) => {{ let _ = writeln!($s, $($a)*); }};
}

const ARCH_ORDER: [&str; 5] = [
    "Update.bsa",
    "Fallout - Meshes.bsa",
    "Fallout - Textures.bsa",
    "Fallout - Textures2.bsa",
    "Fallout - Misc.bsa",
];
const CAT_NAMES: [&str; 5] = ["geometry", "collision", "anim", "extra", "other"];

// ---------- small helpers ----------
fn fc(b: &[u8; 4]) -> FourCC {
    FourCC::new(b)
}
fn ru32(d: &[u8], o: usize) -> Option<u32> {
    d.get(o..o + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn rf32(d: &[u8], o: usize) -> Option<f32> {
    ru32(d, o).map(f32::from_bits)
}
fn fstr(d: &[u8], o: usize) -> String {
    rf32(d, o).map_or(String::new(), |v| format!("{:.4}", v))
}
fn hex(d: &[u8]) -> String {
    d.iter().map(|b| format!("{:02x}", b)).collect()
}
fn csv_field(s: &str) -> String {
    if s.contains(',') || s.contains('"') || s.contains('\n') {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}
fn csv_line(f: &[String]) -> String {
    let mut s = f.iter().map(|x| csv_field(x)).collect::<Vec<_>>().join(",");
    s.push('\n');
    s
}
fn norm_path(s: &str) -> String {
    s.trim().replace('/', "\\").to_lowercase().trim_start_matches('\\').to_string()
}
fn norm_tex(s: &str) -> String {
    let mut p = norm_path(s);
    if let Some(r) = p.strip_prefix("data\\") {
        p = r.to_string();
    }
    if p.is_empty() {
        return p;
    }
    if !p.starts_with("textures\\") {
        p = format!("textures\\{}", p);
    }
    p
}
fn write_out(dir: &Path, name: &str, content: &str) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {}", dir.display(), e))?;
    let p = dir.join(name);
    fs::write(&p, content).map_err(|e| format!("write {}: {}", p.display(), e))
}
fn short(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

// ---------- CLI ----------
struct Cfg {
    data: PathBuf,
    out: PathBuf,
    cmd: String,
    arg: Option<String>,
}

fn parse_args() -> Result<Cfg, String> {
    let mut data = PathBuf::from("/mnt/internal-dsk/SteamLibrary/steamapps/common/Fallout New Vegas/Data");
    let mut out = PathBuf::from("../logs/inventory/");
    let mut pos: Vec<String> = Vec::new();
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--data" => data = PathBuf::from(it.next().ok_or("--data needs a value")?),
            "--out" => out = PathBuf::from(it.next().ok_or("--out needs a value")?),
            _ => pos.push(a),
        }
    }
    let cmd = pos.first().cloned().ok_or("missing command: cell [EDID] | scan-nifs | dds-hist")?;
    Ok(Cfg { data, out, cmd, arg: pos.get(1).cloned() })
}

// ---------- archives ----------
struct Archives {
    list: Vec<(String, bsa::Archive)>,
}

impl Archives {
    fn open(dir: &Path) -> Archives {
        let mut list = Vec::new();
        for n in ARCH_ORDER.iter() {
            let p = dir.join(n);
            match bsa::Archive::open(&p) {
                Ok(a) => list.push((n.to_string(), a)),
                Err(e) => eprintln!("warn: cannot open {}: {:?}", p.display(), e),
            }
        }
        Archives { list }
    }
    fn get(&self, name: &str) -> Option<&bsa::Archive> {
        self.list.iter().find(|(n, _)| n.as_str() == name).map(|(_, a)| a)
    }
    /// Returns (bytes, first archive name, other archives containing the path joined by '|').
    fn read(&self, path: &str) -> Result<(Vec<u8>, String, String), String> {
        let mut hits: Vec<(&String, &bsa::Archive, &bsa::FileEntry)> = Vec::new();
        for (n, a) in &self.list {
            if let Some(fe) = a.find(path) {
                hits.push((n, a, fe));
            }
        }
        let &(n, a, fe) = hits.first().ok_or_else(|| "not found in any archive".to_string())?;
        let data = a.read(fe).map_err(|e| format!("read {}: {:?}", n, e))?;
        let also = hits[1..].iter().map(|h| h.0.clone()).collect::<Vec<_>>().join("|");
        Ok((data, n.clone(), also))
    }
}

// ---------- NIF analysis ----------
#[derive(Default, Clone)]
struct MeshStat {
    nif_ok: bool,
    version: (u32, u32, u32),
    bytes: usize,
    blocks: usize,
    verts: u64,
    tris: u64,
    has_colors: bool,
    has_tangents: bool,
    cat: [u64; 5],
    gb: [u64; 6], // pos, norm, tan, col, uv, idx
    bsx: Option<u32>,
    markers: u32,
    textures: Vec<String>,
    errors: Vec<String>,
    err_kind: String,
    types: BTreeMap<String, (u64, u64, u64)>, // count, bytes, parse fails
}

fn category(t: &str) -> usize {
    if t == "NiTriShapeData" || t == "NiTriStripsData" {
        0
    } else if t.starts_with("bhk") || t.starts_with("hk") {
        1
    } else if t.contains("Controller")
        || t.contains("Interpolator")
        || t.ends_with("KeyframeData")
        || t.ends_with("TransformData")
        || t.ends_with("FloatData")
        || t.ends_with("BoolData")
    {
        2
    } else if t == "NiBinaryExtraData" || t == "NiStringExtraData" || t == "NiIntegerExtraData" {
        3
    } else {
        4
    }
}

fn add_err(m: &mut MeshStat, i: usize, t: &str, e: &nif::NifError) {
    if m.err_kind.is_empty() {
        m.err_kind = nif::error_kind(e).to_string();
    }
    m.errors.push(format!("block {} {}: {}", i, t, e));
}

fn analyze_nif(bytes: &[u8]) -> MeshStat {
    let mut m = MeshStat { bytes: bytes.len(), ..Default::default() };
    let n = match nif::parse_header(bytes) {
        Ok(n) => n,
        Err(e) => {
            m.err_kind = nif::error_kind(&e).to_string();
            m.errors.push(format!("header: {}", e));
            return m;
        }
    };
    m.nif_ok = true;
    m.version = (n.version, n.user_version, n.bs_version);
    m.blocks = n.blocks.len();
    for (i, b) in n.blocks.iter().enumerate() {
        let bb = nif::block_bytes(&n, bytes, i);
        let t = b.type_name.as_str();
        m.cat[category(t)] += bb.len() as u64;
        let mut failed = false;
        match t {
            "NiTriShapeData" | "NiTriStripsData" => match nif::parse_geom_data(t, bb) {
                Ok(g) => {
                    m.verts += g.num_vertices as u64;
                    m.tris += g.num_triangles as u64;
                    m.has_colors |= g.has_colors;
                    m.has_tangents |= g.has_tangents;
                    let v = [
                        g.bytes_positions,
                        g.bytes_normals,
                        g.bytes_tangents,
                        g.bytes_colors,
                        g.bytes_uvs,
                        g.bytes_indices,
                    ];
                    for k in 0..6 {
                        m.gb[k] += v[k] as u64;
                    }
                }
                Err(e) => {
                    failed = true;
                    add_err(&mut m, i, t, &e);
                }
            },
            "BSShaderTextureSet" => match nif::parse_texture_set(bb) {
                Ok(v) => {
                    for s in v {
                        let p = norm_tex(&s);
                        if !p.is_empty() {
                            m.textures.push(p);
                        }
                    }
                }
                Err(e) => {
                    failed = true;
                    add_err(&mut m, i, t, &e);
                }
            },
            "BSXFlags" => match nif::parse_bsx_flags(bb) {
                Ok(v) => m.bsx = Some(v),
                Err(e) => {
                    failed = true;
                    add_err(&mut m, i, t, &e);
                }
            },
            _ => {}
        }
        if t.ends_with("Node") || t.starts_with("NiTri") {
            if let Some(nm) = nif::node_name(&n, bb) {
                if nm.contains("EditorMarker") {
                    m.markers += 1;
                }
            }
        }
        let e = m.types.entry(t.to_string()).or_insert((0, 0, 0));
        e.0 += 1;
        e.1 += bb.len() as u64;
        if failed {
            e.2 += 1;
        }
    }
    m
}

// ---------- DDS ----------
#[derive(Clone)]
struct DdsInfo {
    fourcc: String,
    w: u32,
    h: u32,
    mips: u32,
    full: u64,
    capped: u64,
    cap_ok: bool,
}

fn parse_dds(b: &[u8]) -> Result<DdsInfo, String> {
    if b.len() < 128 || &b[0..4] != b"DDS " {
        return Err("bad DDS header".to_string());
    }
    let h = ru32(b, 12).unwrap_or(0);
    let w = ru32(b, 16).unwrap_or(0);
    let mips = ru32(b, 28).unwrap_or(1).clamp(1, 32);
    let pf = ru32(b, 80).unwrap_or(0);
    let faces: u64 = if ru32(b, 112).unwrap_or(0) & 0x200 != 0 { 6 } else { 1 };
    let (fourcc, block) = if pf & 4 != 0 {
        let f = String::from_utf8_lossy(&b[84..88]).into_owned();
        let bs = if f == "DXT1" || f == "ATI1" { 8u64 } else { 16u64 };
        (f, Some(bs))
    } else {
        (format!("RAW{}", ru32(b, 88).unwrap_or(0)), None)
    };
    let bits = ru32(b, 88).unwrap_or(0) as u64;
    let (mut full, mut capped) = (0u64, 0u64);
    for i in 0..mips {
        let lw = (w >> i).max(1) as u64;
        let lh = (h >> i).max(1) as u64;
        let sz = match block {
            Some(bs) => ((lw + 3) / 4).max(1) * ((lh + 3) / 4).max(1) * bs,
            None => (lw * lh * bits / 8).max(1),
        } * faces;
        full += sz;
        if lw.max(lh) <= 512 {
            capped += sz;
        }
    }
    Ok(DdsInfo { fourcc, w, h, mips, full, capped, cap_ok: capped > 0 })
}

fn dds_row(path: &str, arch: &str, also: &str, d: &DdsInfo) -> String {
    csv_line(&[
        path.to_string(),
        arch.to_string(),
        also.to_string(),
        d.fourcc.clone(),
        d.w.to_string(),
        d.h.to_string(),
        d.mips.to_string(),
        d.full.to_string(),
        d.capped.to_string(),
        d.cap_ok.to_string(),
    ])
}
const DDS_HDR: &str = "path,archive,also_in,fourcc,w,h,mips,bytes_full,bytes_capped,cap_ok\n";

// ---------- cell ----------
struct BaseInfo {
    kind: String,
    edid: String,
    modl: String,
}

fn decode_xcll(d: &[u8]) -> String {
    let mut s = String::new();
    let rgba = |o: usize| match d.get(o..o + 4) {
        Some(x) => format!("{},{},{},{}", x[0], x[1], x[2], x[3]),
        None => "-".to_string(),
    };
    let f = |o: usize| rf32(d, o).map_or("-".to_string(), |v| format!("{}", v));
    let i = |o: usize| ru32(d, o).map_or("-".to_string(), |v| format!("{}", v as i32));
    w!(s, "  ambient RGBA      {}", rgba(0));
    w!(s, "  directional RGBA  {}", rgba(4));
    w!(s, "  fog RGBA          {}", rgba(8));
    w!(s, "  fog near          {}", f(12));
    w!(s, "  fog far           {}", f(16));
    w!(s, "  dir rot XY        {}", i(20));
    w!(s, "  dir rot Z         {}", i(24));
    w!(s, "  dir fade          {}", f(28));
    w!(s, "  fog clip          {}", f(32));
    w!(s, "  fog power         {}", f(36));
    if d.len() > 40 {
        w!(s, "  extra bytes       {}", hex(&d[40..]));
    }
    s
}

fn cmd_cell(cfg: &Cfg) -> Result<(), String> {
    let edid = cfg.arg.clone().unwrap_or_else(|| "GSDocMitchellHouse".to_string());
    let arch = Archives::open(&cfg.data);
    let esm_path = cfg.data.join("FalloutNV.esm");
    let plugin = Plugin::open(&esm_path).map_err(|e| format!("open {}: {:?}", esm_path.display(), e))?;
    let cell_e = plugin
        .find_by_editor_id(&edid, Some(fc(b"CELL")))
        .map_err(|e| format!("find cell: {:?}", e))?
        .ok_or_else(|| format!("CELL '{}' not found", edid))?;
    let cell_id = cell_e.header.form_id.0;
    let mut s = String::new();
    w!(s, "== CELL {} ==", edid);
    w!(s, "form id {:08x}  header flags {:#x}", cell_id, cell_e.header.flags);
    match plugin.record(cell_e) {
        Ok(rec) => match rec.get(fc(b"XCLL")) {
            Some(x) => {
                w!(s, "XCLL ({} bytes) {}", x.data.len(), hex(&x.data));
                s.push_str(&decode_xcll(&x.data));
            }
            None => w!(s, "XCLL: none"),
        },
        Err(e) => w!(s, "CELL record read error: {:?}", e),
    }

    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let mut bases: HashMap<u32, Option<BaseInfo>> = HashMap::new();
    let mut mesh_uses: BTreeMap<String, u64> = BTreeMap::new();
    let mut refs_csv = csv_line(
        &"kind,form_id,flags,deleted,disabled,persistent,base,base_kind,base_edid,modl,px,py,pz,rx,ry,rz,scale,note"
            .split(',')
            .map(|x| x.to_string())
            .collect::<Vec<_>>(),
    );
    let (mut non_static, mut lights, mut n_del, mut n_dis, mut n_err, mut n_nobase) = (0u64, 0u64, 0u64, 0u64, 0u64, 0u64);
    let mut base_set: BTreeSet<u32> = BTreeSet::new();
    let mut total_refs = 0u64;

    for e in plugin.records() {
        if e.cell.as_ref().map(|c| c.0) != Some(cell_id) {
            continue;
        }
        total_refs += 1;
        let kind = e.header.kind.to_string();
        *kinds.entry(kind.clone()).or_insert(0) += 1;
        let fl = e.header.flags;
        let del = fl & flags::DELETED != 0;
        let dis = fl & flags::INITIALLY_DISABLED != 0;
        let per = fl & flags::PERSISTENT != 0;
        if del {
            n_del += 1;
        }
        if dis {
            n_dis += 1;
        }
        let rec = match plugin.record(e) {
            Ok(r) => r,
            Err(er) => {
                n_err += 1;
                refs_csv.push_str(&csv_line(&[
                    kind,
                    format!("{:08x}", e.header.form_id.0),
                    format!("{:#x}", fl),
                    del.to_string(),
                    dis.to_string(),
                    per.to_string(),
                    String::new(), String::new(), String::new(), String::new(),
                    String::new(), String::new(), String::new(), String::new(), String::new(), String::new(), String::new(),
                    format!("record error: {:?}", er),
                ]));
                continue;
            }
        };
        let base = rec.get(fc(b"NAME")).and_then(|x| ru32(&x.data, 0));
        let (dp, dr) = match rec.get(fc(b"DATA")) {
            Some(x) => (
                [fstr(&x.data, 0), fstr(&x.data, 4), fstr(&x.data, 8)],
                [fstr(&x.data, 12), fstr(&x.data, 16), fstr(&x.data, 20)],
            ),
            None => Default::default(),
        };
        let scale = rec.get(fc(b"XSCL")).and_then(|x| rf32(&x.data, 0)).unwrap_or(1.0);
        let mut note = String::new();
        let mut info_cols = [String::new(), String::new(), String::new()];
        let mut is_static = false;
        match base {
            None => {
                n_nobase += 1;
                note.push_str("no NAME");
            }
            Some(b) => {
                base_set.insert(b);
                let entry = bases.entry(b).or_insert_with(|| {
                    let be = plugin.get(FormId(b))?;
                    let br = plugin.record(be).ok()?;
                    Some(BaseInfo {
                        kind: be.header.kind.to_string(),
                        edid: br.editor_id().unwrap_or_default(),
                        modl: br.get(fc(b"MODL")).map(|x| x.zstring()).unwrap_or_default(),
                    })
                });
                match entry {
                    None => {
                        n_nobase += 1;
                        note.push_str("base not found");
                    }
                    Some(bi) => {
                        info_cols = [bi.kind.clone(), bi.edid.clone(), bi.modl.clone()];
                        if bi.kind == "LIGH" {
                            lights += 1;
                        }
                        if !bi.modl.is_empty() && bi.kind != "NPC_" && bi.kind != "CREA" {
                            is_static = true;
                            if !del {
                                let p = format!("meshes\\{}", norm_path(&bi.modl));
                                *mesh_uses.entry(p).or_insert(0) += 1;
                            }
                        }
                    }
                }
            }
        }
        if !is_static {
            non_static += 1;
            if !note.is_empty() {
                note.push(';');
            }
            note.push_str("non-static");
        }
        refs_csv.push_str(&csv_line(&[
            kind,
            format!("{:08x}", e.header.form_id.0),
            format!("{:#x}", fl),
            del.to_string(),
            dis.to_string(),
            per.to_string(),
            base.map_or(String::new(), |b| format!("{:08x}", b)),
            info_cols[0].clone(),
            info_cols[1].clone(),
            info_cols[2].clone(),
            dp[0].clone(), dp[1].clone(), dp[2].clone(),
            dr[0].clone(), dr[1].clone(), dr[2].clone(),
            format!("{:.4}", scale),
            note,
        ]));
    }

    // meshes
    let mut meshes: BTreeMap<String, (MeshStat, String, String, u64)> = BTreeMap::new();
    let mut missing_meshes = 0u64;
    for (path, uses) in &mesh_uses {
        match arch.read(path) {
            Ok((data, a, also)) => {
                let m = analyze_nif(&data);
                meshes.insert(path.clone(), (m, a, also, *uses));
            }
            Err(e) => {
                missing_meshes += 1;
                let m = MeshStat { errors: vec![format!("missing: {}", e)], err_kind: "Missing".into(), ..Default::default() };
                meshes.insert(path.clone(), (m, String::new(), String::new(), *uses));
            }
        }
    }
    let mut meshes_csv = csv_line(
        &"path,archive,also_in,bytes,blocks,verts,tris,has_colors,has_tangents,geometry,collision,anim,extra,other,b_pos,b_norm,b_tan,b_col,b_uv,b_idx,bsx,editor_markers,textures,uses,error"
            .split(',').map(|x| x.to_string()).collect::<Vec<_>>(),
    );
    let mut blocks_agg: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    let mut tex_set: BTreeSet<String> = BTreeSet::new();
    let (mut uv, mut ut, mut iv, mut it_) = (0u64, 0u64, 0u64, 0u64);
    let mut cat_tot = [0u64; 5];
    let mut parse_errors = 0u64;
    for (path, (m, a, also, uses)) in &meshes {
        uv += m.verts;
        ut += m.tris;
        iv += m.verts * uses;
        it_ += m.tris * uses;
        for k in 0..5 {
            cat_tot[k] += m.cat[k];
        }
        if !m.errors.is_empty() {
            parse_errors += m.errors.len() as u64;
        }
        for (t, v) in &m.types {
            let e = blocks_agg.entry(t.clone()).or_insert((0, 0, 0));
            e.0 += v.0;
            e.1 += v.1;
            e.2 += v.2;
        }
        for t in &m.textures {
            tex_set.insert(t.clone());
        }
        let mut row = vec![
            path.clone(), a.clone(), also.clone(), m.bytes.to_string(), m.blocks.to_string(),
            m.verts.to_string(), m.tris.to_string(), m.has_colors.to_string(), m.has_tangents.to_string(),
        ];
        row.extend(m.cat.iter().map(|x| x.to_string()));
        row.extend(m.gb.iter().take(6).map(|x| x.to_string()));
        row.push(m.bsx.map_or(String::new(), |b| format!("{:#x}", b)));
        row.push(m.markers.to_string());
        row.push(m.textures.len().to_string());
        row.push(uses.to_string());
        row.push(short(&m.errors.join("; "), 300));
        meshes_csv.push_str(&csv_line(&row));
    }

    // textures
    let mut tex_csv = String::from(DDS_HDR);
    let (mut tex_missing, mut tfull, mut tcap, mut tcap_bad) = (0u64, 0u64, 0u64, 0u64);
    let mut tex_errs: Vec<String> = Vec::new();
    for t in &tex_set {
        match arch.read(t) {
            Ok((data, a, also)) => match parse_dds(&data[..data.len().min(128)]) {
                Ok(d) => {
                    tfull += d.full;
                    tcap += d.capped;
                    if !d.cap_ok {
                        tcap_bad += 1;
                    }
                    tex_csv.push_str(&dds_row(t, &a, &also, &d));
                }
                Err(e) => {
                    parse_errors += 1;
                    tex_errs.push(format!("{}: {}", t, e));
                }
            },
            Err(e) => {
                tex_missing += 1;
                tex_errs.push(format!("{}: {}", t, e));
            }
        }
    }
    let proj_geo: u64 = meshes.values().map(|(m, _, _, u)| u * (m.verts * 16 + m.tris * 6)).sum();

    w!(s, "\n== TOTALS ==");
    w!(s, "refs total {}  (deleted {}, initially disabled {}, record errors {}, no/unknown base {})", total_refs, n_del, n_dis, n_err, n_nobase);
    for (k, v) in &kinds {
        w!(s, "  refs {}: {}", k, v);
    }
    w!(s, "unique bases {}  non-static refs {}  LIGH refs {}", base_set.len(), non_static, lights);
    w!(s, "unique meshes {}  missing meshes {}", meshes.len(), missing_meshes);
    w!(s, "vertices unique {}  instanced {}", uv, iv);
    w!(s, "triangles unique {}  instanced {}", ut, it_);
    for k in 0..5 {
        w!(s, "nif bytes {}: {}", CAT_NAMES[k], cat_tot[k]);
    }
    w!(s, "textures unique {}  missing {}  cap_ok=false {}", tex_set.len(), tex_missing, tcap_bad);
    w!(s, "texture bytes full {}  capped@512 {}", tfull, tcap);
    w!(s, "projected geometry bytes (verts*16 + tris*6, per instance) {}", proj_geo);
    w!(s, "projected pack bytes (geometry + capped textures) {}", proj_geo + tcap);
    w!(s, "parse error count {}", parse_errors);
    for e in tex_errs.iter().take(50) {
        w!(s, "  tex issue: {}", e);
    }
    let mut blocks_csv = String::from("type,count,bytes,parse_fail\n");
    for (t, v) in &blocks_agg {
        blocks_csv.push_str(&csv_line(&[t.clone(), v.0.to_string(), v.1.to_string(), v.2.to_string()]));
    }
    let dir = cfg.out.join(&edid);
    write_out(&dir, "summary.txt", &s)?;
    write_out(&dir, "refs.csv", &refs_csv)?;
    write_out(&dir, "meshes.csv", &meshes_csv)?;
    write_out(&dir, "textures.csv", &tex_csv)?;
    write_out(&dir, "blocks.csv", &blocks_csv)?;
    print!("{}", s);
    Ok(())
}

// ---------- scan-nifs ----------
fn cmd_scan(cfg: &Cfg) -> Result<(), String> {
    let arch = Archives::open(&cfg.data);
    let (mut total, mut ok) = (0u64, 0u64);
    let mut kinds: BTreeMap<String, u64> = BTreeMap::new();
    let mut vers: BTreeMap<(u32, u32, u32), u64> = BTreeMap::new();
    let mut types: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    let mut fails = String::from("path,error\n");
    let mut fail_lines = 0usize;
    for name in ["Update.bsa", "Fallout - Meshes.bsa"] {
        let a = match arch.get(name) {
            Some(a) => a,
            None => continue,
        };
        for fe in a.files() {
            if !fe.path.ends_with(".nif") {
                continue;
            }
            total += 1;
            if total % 1000 == 0 {
                eprintln!("scan-nifs: {} files", total);
            }
            let mut err: Option<(String, String)> = None;
            match a.read(fe) {
                Ok(data) => {
                    let m = analyze_nif(&data);
                    if m.nif_ok {
                        *vers.entry(m.version).or_insert(0) += 1;
                    }
                    for (t, v) in &m.types {
                        let e = types.entry(t.clone()).or_insert((0, 0, 0));
                        e.0 += v.0;
                        e.1 += v.1;
                        e.2 += v.2;
                    }
                    if !m.errors.is_empty() {
                        err = Some((m.err_kind.clone(), short(&m.errors.join("; "), 300)));
                    }
                }
                Err(e) => err = Some(("Read".to_string(), format!("{:?}", e))),
            }
            match err {
                None => ok += 1,
                Some((k, msg)) => {
                    *kinds.entry(k).or_insert(0) += 1;
                    if fail_lines < 2000 {
                        fails.push_str(&csv_line(&[format!("{}:{}", name, fe.path), msg]));
                        fail_lines += 1;
                    }
                }
            }
        }
    }
    let mut s = String::new();
    let failed = total - ok;
    w!(s, "nif files {}  ok {}  failed {}  ({:.2}% ok)", total, ok, failed, if total > 0 { ok as f64 * 100.0 / total as f64 } else { 0.0 });
    w!(s, "\nfailures by error kind:");
    for (k, v) in &kinds {
        w!(s, "  {}: {}", k, v);
    }
    w!(s, "\nversion histogram (version/user/bs):");
    for ((v, u, b), c) in &vers {
        w!(s, "  {:#010x}/{}/{}: {}", v, u, b, c);
    }
    let mut top: Vec<(&String, &(u64, u64, u64))> = types.iter().filter(|(_, v)| v.2 > 0).collect();
    top.sort_by(|a, b| b.1 .2.cmp(&a.1 .2));
    w!(s, "\ntop failing block types:");
    for (t, v) in top.iter().take(20) {
        w!(s, "  {}: {} fails of {}", t, v.2, v.0);
    }
    let mut blocks_csv = String::from("type,count,bytes,parse_fail\n");
    for (t, v) in &types {
        blocks_csv.push_str(&csv_line(&[t.clone(), v.0.to_string(), v.1.to_string(), v.2.to_string()]));
    }
    let dir = cfg.out.join("scan-nifs");
    write_out(&dir, "summary.txt", &s)?;
    write_out(&dir, "blocks.csv", &blocks_csv)?;
    write_out(&dir, "failures.csv", &fails)?;
    print!("{}", s);
    Ok(())
}

// ---------- dds-hist ----------
fn bucket(m: u32) -> usize {
    match m {
        0..=64 => 0,
        65..=128 => 1,
        129..=256 => 2,
        257..=512 => 3,
        513..=1024 => 4,
        1025..=2048 => 5,
        _ => 6,
    }
}
const BUCKETS: [&str; 7] = ["<=64", "128", "256", "512", "1024", "2048", ">2048"];

fn suffix_of(path: &str) -> &'static str {
    let file = path.rsplit('\\').next().unwrap_or(path);
    let stem = file.strip_suffix(".dds").unwrap_or(file);
    for s in ["_n", "_s", "_g", "_m", "_e"] {
        if stem.ends_with(s) {
            return s;
        }
    }
    "none"
}

fn cmd_dds(cfg: &Cfg) -> Result<(), String> {
    let arch = Archives::open(&cfg.data);
    let mut by_fourcc: BTreeMap<String, u64> = BTreeMap::new();
    let mut by_size: BTreeMap<(String, usize), u64> = BTreeMap::new();
    let mut by_suffix: BTreeMap<&'static str, (u64, u64, u64)> = BTreeMap::new();
    let mut csv = String::from(DDS_HDR);
    let (mut n, mut bad, mut no_mips, mut full, mut capped) = (0u64, 0u64, 0u64, 0u64, 0u64);
    let mut bad_list: Vec<String> = Vec::new();
    for name in ["Fallout - Textures.bsa", "Fallout - Textures2.bsa", "Update.bsa"] {
        let a = match arch.get(name) {
            Some(a) => a,
            None => continue,
        };
        for fe in a.files() {
            if !fe.path.ends_with(".dds") {
                continue;
            }
            n += 1;
            if n % 1000 == 0 {
                eprintln!("dds-hist: {} files", n);
            }
            let res = a.read(fe).map_err(|e| format!("{:?}", e)).and_then(|d| parse_dds(&d[..d.len().min(128)]));
            match res {
                Err(e) => {
                    bad += 1;
                    if bad_list.len() < 200 {
                        bad_list.push(format!("{}:{}: {}", name, fe.path, e));
                    }
                }
                Ok(d) => {
                    *by_fourcc.entry(d.fourcc.clone()).or_insert(0) += 1;
                    let mx = d.w.max(d.h);
                    *by_size.entry((d.fourcc.clone(), bucket(mx))).or_insert(0) += 1;
                    let expected = 32 - mx.max(1).leading_zeros();
                    if d.mips < expected {
                        no_mips += 1;
                    }
                    full += d.full;
                    capped += d.capped;
                    let e = by_suffix.entry(suffix_of(&fe.path)).or_insert((0, 0, 0));
                    e.0 += 1;
                    e.1 += d.full;
                    e.2 += d.capped;
                    csv.push_str(&dds_row(&fe.path, name, "", &d));
                }
            }
        }
    }
    let mut s = String::new();
    w!(s, "dds files {}  unreadable {}", n, bad);
    w!(s, "files without full mip chain {}", no_mips);
    w!(s, "total bytes full {}  capped@512 {}", full, capped);
    w!(s, "\ncount by fourCC:");
    for (k, v) in &by_fourcc {
        w!(s, "  {}: {}", k, v);
    }
    w!(s, "\nsize histogram (max(w,h)) per fourCC:");
    for (k, _) in &by_fourcc {
        let row: Vec<String> = (0..7)
            .map(|b| format!("{}={}", BUCKETS[b], by_size.get(&(k.clone(), b)).copied().unwrap_or(0)))
            .collect();
        w!(s, "  {}: {}", k, row.join("  "));
    }
    w!(s, "\nby suffix (count / bytes full / bytes capped):");
    for (k, v) in &by_suffix {
        w!(s, "  {}: {} / {} / {}", k, v.0, v.1, v.2);
    }
    if !bad_list.is_empty() {
        w!(s, "\nunreadable (first {}):", bad_list.len());
        for b in &bad_list {
            w!(s, "  {}", b);
        }
    }
    let dir = cfg.out.join("dds-hist");
    write_out(&dir, "summary.txt", &s)?;
    write_out(&dir, "textures.csv", &csv)?;
    print!("{}", s);
    Ok(())
}

fn main() {
    let cfg = match parse_args() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {}\nusage: fnv-inventory [--data DIR] [--out DIR] <cell [EDITOR_ID] | scan-nifs | dds-hist>", e);
            std::process::exit(2);
        }
    };
    let r = match cfg.cmd.as_str() {
        "cell" => cmd_cell(&cfg),
        "scan-nifs" => cmd_scan(&cfg),
        "dds-hist" => cmd_dds(&cfg),
        other => Err(format!("unknown command '{}'", other)),
    };
    if let Err(e) = r {
        eprintln!("error: {}", e);
        std::process::exit(1);
    }
}
