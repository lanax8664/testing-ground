//! DXT textures with their whole mip chain on the Vita, without vitaGL's per-level path.
//!
//! vitaGL grows a compressed texture's storage with `sceClibMspaceRealloc` for every mip level
//! above 0, and that copy ran past the end of the VRAM pool on the user's Vita (two core dumps).
//! Instead the chain is built here in one allocation and handed to vitaGL as it is:
//! - each level's 4×4 blocks are reordered into the GPU's swizzled (Morton) order, the same
//!   ordering vitaGL's `SwizzleTexData64Bpp/128Bpp` produce (x bits on the odd positions,
//!   y bits on the even ones, inside a square tile as wide as the smaller side);
//! - levels follow each other with no padding, each `ceil(w/4)·ceil(h/4)` blocks (vitaGL's
//!   `gpu_get_compressed_mip_offset`);
//! - `vglForceAllocAligned(.., for_gpu)` allocates it in vitaGL's GPU pools and
//!   `vglSetupTexture(GL_TEXTURE_2D, data, format, SWIZZLED, w, h, levels)` installs it.

/// Copies `bw`×`bh` blocks of `block` bytes from row-major `src` into swizzled `dst`.
/// Both block counts must be powers of two.
pub fn swizzle_blocks(dst: &mut [u8], src: &[u8], bw: u32, bh: u32, block: usize) {
    let tile = bw.min(bh).max(1);
    let low = tile * tile - 1;
    let xmask: u32 = 0xAAAA_AAAA | !low;
    let ymask: u32 = 0x5555_5555 | !low;
    let mut yt: u32 = 0;
    for y in 0..bh {
        let mut xt: u32 = 0;
        for x in 0..bw {
            let d = (xt.wrapping_add(yt)) as usize * block;
            let s = (y * bw + x) as usize * block;
            dst[d..d + block].copy_from_slice(&src[s..s + block]);
            xt = xt.wrapping_sub(xmask) & xmask;
        }
        yt = yt.wrapping_sub(ymask) & ymask;
    }
}

/// Block grid of one level.
pub fn blocks(w: u32, h: u32) -> (u32, u32) {
    (w.div_ceil(4).max(1), h.div_ceil(4).max(1))
}

/// Builds the swizzled chain of `levels` (each: width, height, row-major block data).
/// None when a level's size does not match its dimensions or a block grid is not a power of two.
pub fn build_chain(levels: &[(u32, u32, &[u8])], block: usize) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for &(w, h, data) in levels {
        let (bw, bh) = blocks(w, h);
        if !bw.is_power_of_two() || !bh.is_power_of_two() {
            return None;
        }
        let size = bw as usize * bh as usize * block;
        if data.len() < size {
            return None;
        }
        let at = out.len();
        out.resize(at + size, 0);
        swizzle_blocks(&mut out[at..], &data[..size], bw, bh, block);
    }
    Some(out)
}

#[cfg(target_os = "vita")]
mod ffi {
    use core::ffi::{c_int, c_uint, c_void};
    extern "C" {
        pub fn vglForceAllocAligned(alignment: c_uint, size: c_uint, for_gpu: u8) -> *mut c_void;
        pub fn vglSetupTexture(target: c_uint, data: *mut c_void, format: c_uint, ty: c_uint, w: c_int, h: c_int, mips: c_int);
    }
}

pub const GXM_UBC1_ABGR: u32 = 0x8500_0000;
pub const GXM_UBC2_ABGR: u32 = 0x8600_0000;
pub const GXM_UBC3_ABGR: u32 = 0x8700_0000;
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
const GXM_TEXTURE_SWIZZLED: u32 = 0;
#[cfg_attr(not(target_os = "vita"), allow(dead_code))]
const GL_TEXTURE_2D: u32 = 0x0DE1;

/// Installs a built chain into the texture bound to GL_TEXTURE_2D. Set its min filter (with
/// mipmaps) before calling: vitaGL keeps the descriptor's mip count only when mipmapping is on.
#[cfg(target_os = "vita")]
pub fn install(chain: &[u8], format: u32, w: u32, h: u32, levels: u32) -> bool {
    unsafe {
        let ptr = ffi::vglForceAllocAligned(256, chain.len() as u32, 1);
        if ptr.is_null() {
            return false;
        }
        core::ptr::copy_nonoverlapping(chain.as_ptr(), ptr.cast::<u8>(), chain.len());
        ffi::vglSetupTexture(GL_TEXTURE_2D, ptr, format, GXM_TEXTURE_SWIZZLED, w as i32, h as i32, levels as i32);
    }
    true
}

#[cfg(not(target_os = "vita"))]
pub fn install(_chain: &[u8], _format: u32, _w: u32, _h: u32, _levels: u32) -> bool {
    false // desktop GL takes the levels one by one
}

#[cfg(test)]
mod tests {
    use super::*;

    fn order(bw: u32, bh: u32) -> Vec<u8> {
        let src: Vec<u8> = (0..(bw * bh) as u8).collect();
        let mut dst = vec![0u8; src.len()];
        swizzle_blocks(&mut dst, &src, bw, bh, 1);
        dst
    }

    #[test]
    fn square_is_morton_with_x_on_odd_bits() {
        // 2x2: (0,0)->0, (0,1)->1, (1,0)->2, (1,1)->3; dst holds the row-major source index.
        assert_eq!(order(2, 2), vec![0, 2, 1, 3]);
        // 4x4: index of (x=3, y=0) is x bits on odd positions: 0b1010 = 10.
        let d = order(4, 4);
        assert_eq!(d[10], 3);
        // index 5 = 0b0101: y bits (even positions) = 0b11, x bits (odd) = 0 -> (x=0, y=3) = 12.
        assert_eq!(d[5], 12);
    }

    #[test]
    fn wide_texture_lays_tiles_side_by_side() {
        // 4x2 blocks: tile 2x2; the second tile (x=2..3) starts at 4.
        let d = order(4, 2);
        assert_eq!(&d[0..4], &[0, 4, 1, 5]);
        assert_eq!(&d[4..8], &[2, 6, 3, 7]);
    }

    #[test]
    fn chain_sizes_follow_block_counts() {
        let l0 = vec![1u8; 8 * 4]; // 8x8 texels = 2x2 blocks of 8 bytes
        let l1 = vec![2u8; 8]; // 4x4
        let l2 = vec![3u8; 8]; // 2x2 still one block
        let c = build_chain(&[(8, 8, &l0), (4, 4, &l1), (2, 2, &l2)], 8).unwrap();
        assert_eq!(c.len(), 32 + 8 + 8);
        assert!(build_chain(&[(12, 4, &l0)], 8).is_none()); // 3 blocks wide: not a power of two
    }
}
