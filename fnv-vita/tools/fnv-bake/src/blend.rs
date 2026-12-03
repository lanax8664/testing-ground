//! c-040 (round 16, GPT-6 adopted): pack material flag bits. 0 alpha test, 1 blend, 2 two-sided, 3 decal, 4 vertex
//! colours, 5 = sorted translucent pass, 6 = disable Z test, 7 = disable Z write, 8-11 src, 12-15 dst blend factors.
#![allow(dead_code)]
const F_ALPHA_TEST: u16 = 1 << 0;
const F_BLEND: u16 = 1 << 1;
const F_TWO_SIDED: u16 = 1 << 2;
const F_DECAL: u16 = 1 << 3;
const F_VERTEX_COLOURS: u16 = 1 << 4;
const F_TRANSLUCENT: u16 = 1 << 5;
const F_NO_Z_TEST: u16 = 1 << 6;
const F_NO_Z_WRITE: u16 = 1 << 7;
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
    // NiZBufferProperty bits 0/1 control test/write. The NoLighting shader has
    // equivalent controls in Flags 1 bit 31 and Flags 2 bit 0.
    let (z_test, z_write) = if let Some(z) = zbuf {
        (z & 1 != 0, z & 2 != 0)
    } else if mat.no_lighting {
        (mat.shader_flags & (1 << 31) != 0, mat.shader_flags2 & 1 != 0)
    } else {
        (true, true)
    };
    if !z_test { flags |= F_NO_Z_TEST; }
    if !z_write { flags |= F_NO_Z_WRITE; }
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

#[cfg(test)]
mod tests {
    use super::{blend_bits, F_NO_Z_TEST, F_NO_Z_WRITE};
    use nif::scene::Material;

    #[test]
    fn ni_zbuffer_property_test_and_write_bits_are_preserved() {
        let material = Material::default();
        let (flags, _) = blend_bits(&material, Some(0));
        assert_eq!(flags & (F_NO_Z_TEST | F_NO_Z_WRITE), F_NO_Z_TEST | F_NO_Z_WRITE);

        let (flags, _) = blend_bits(&material, Some(3));
        assert_eq!(flags & (F_NO_Z_TEST | F_NO_Z_WRITE), 0);
    }

    #[test]
    fn no_lighting_shader_z_flags_are_used_without_a_zbuffer_property() {
        let mut material = Material::default();
        material.no_lighting = true;
        let (flags, _) = blend_bits(&material, None);
        assert_eq!(flags & (F_NO_Z_TEST | F_NO_Z_WRITE), F_NO_Z_TEST | F_NO_Z_WRITE);

        material.shader_flags |= 1 << 31;
        material.shader_flags2 |= 1;
        let (flags, _) = blend_bits(&material, None);
        assert_eq!(flags & (F_NO_Z_TEST | F_NO_Z_WRITE), 0);
    }
}
