//! c-040 (round 16, GPT-6 adopted): pack material flag bits. 0 alpha test, 1 blend, 2 two-sided, 3 decal, 4 vertex
//! colours, 5 = draw in the sorted translucent pass, 8-11 src factor, 12-15 dst factor (NIF enum 0..10).
#![allow(dead_code)]
const F_ALPHA_TEST: u16 = 1 << 0;
const F_BLEND: u16 = 1 << 1;
const F_TWO_SIDED: u16 = 1 << 2;
const F_DECAL: u16 = 1 << 3;
const F_VERTEX_COLOURS: u16 = 1 << 4;
const F_TRANSLUCENT: u16 = 1 << 5;
const SRC_SHIFT: u32 = 8;
const DST_SHIFT: u32 = 12;

pub fn blend_bits(
    mat: &nif::scene::Material,
    zbuf: Option<u16>,
) -> (u16, u8) {
    let mut flags = 0u16;
    let (af, alpha_ref) = mat.alpha.unwrap_or((0, 0));
    let alpha_test = af & (1 << 9) != 0;
    let blend = af & 1 != 0;
    if alpha_test { flags |= F_ALPHA_TEST; }
    if blend { flags |= F_BLEND; }
    if mat.two_sided { flags |= F_TWO_SIDED; }
    if mat.decal { flags |= F_DECAL; }
    if mat.vertex_colors { flags |= F_VERTEX_COLOURS; }

    let src = (af >> 1) & 0x0f;
    let dst = (af >> 5) & 0x0f;
    let (src, dst) = if src <= 10 && dst <= 10 {
        (src as u16, dst as u16)
    } else {
        (6u16, 7u16) // conventional SRC_ALPHA / ONE_MINUS_SRC_ALPHA
    };
    flags |= src << SRC_SHIFT;
    flags |= dst << DST_SHIFT;

    // Bit 1 set = Z read/write. Missing property uses engine default.
    let z_write = zbuf.map(|f| f & 2 != 0).unwrap_or(true);
    if blend && (mat.alpha_mul < 0.999 || !z_write) {
        flags |= F_TRANSLUCENT;
    }
    (flags, alpha_ref)
}

#[derive(Clone, Copy, Debug, Default)]
pub struct TextureAlphaStats {
    pub has_zero: bool,
    pub has_opaque: bool,
    pub fractional: bool, // at least one decoded alpha strictly between 0 and 255
}

pub fn apply_texture_alpha_classification(
    flags: u16,
    alpha: TextureAlphaStats,
    alpha_mul: f32,
) -> u16 {
    if flags & F_BLEND == 0 { return flags & !F_TRANSLUCENT; }
    if alpha.fractional || alpha_mul < 0.999 {
        flags | F_TRANSLUCENT
    } else {
        // Binary 0/255 coverage belongs in alpha test, not the sorted glass pass.
        flags & !F_TRANSLUCENT
    }
}
