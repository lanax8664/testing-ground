//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

// c-222 (owner): default stays 960x544 so tests are comparable; lowering it is the owner's choice via resolution.txt
pub(crate) const DEFAULT_RENDER_SIZE: RenderSize = RenderSize {
    width: 960,
    height: 544,
};
pub(crate) const DISPLAY_ASPECT: f32 = 960.0 / 544.0;

pub(crate) static RENDER_WIDTH: AtomicU32 = AtomicU32::new(DEFAULT_RENDER_SIZE.width);
pub(crate) static RENDER_HEIGHT: AtomicU32 = AtomicU32::new(DEFAULT_RENDER_SIZE.height);
pub(crate) static FRAME_GL_DRAWS: AtomicU32 = AtomicU32::new(0);
pub(crate) static FRAME_GL_TEX_BINDS: AtomicU32 = AtomicU32::new(0);
pub(crate) type OpaqueDraw = (f32, u32, u8, u16, i32, i32);
pub(crate) fn sort_opaque_front_to_back(draws: &mut [OpaqueDraw]) {
    draws.sort_unstable_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(&b.1))
            .then_with(|| a.2.cmp(&b.2))
            .then_with(|| a.3.cmp(&b.3))
    });
}

pub(crate) fn parse_render_size(value: &str) -> RenderSize {
    match value.trim() {
        "960x544" => RenderSize { width: 960, height: 544 },
        "720x408" => RenderSize { width: 720, height: 408 },
        "640x368" => RenderSize { width: 640, height: 368 },
        _ => DEFAULT_RENDER_SIZE,
    }
}

impl RenderSize {
    pub(crate) fn projection_aspect(self) -> f32 {
        if self.width == 640 && self.height == 368 {
            DISPLAY_ASPECT
        } else {
            self.width as f32 / self.height as f32
        }
    }

    pub(crate) fn map_hud_point(
        self,
        x: f32,
        y: f32,
        logical_w: f32,
        logical_h: f32,
    ) -> [f32; 2] {
        [
            x * self.width as f32 / logical_w,
            y * self.height as f32 / logical_h,
        ]
    }

    pub(crate) fn map_hud_rect(
        self,
        rect: [f32; 4],
        logical_w: f32,
        logical_h: f32,
    ) -> [f32; 4] {
        let top_left = self.map_hud_point(rect[0], rect[1], logical_w, logical_h);
        let bottom_right = self.map_hud_point(
            rect[0] + rect[2],
            rect[1] + rect[3],
            logical_w,
            logical_h,
        );
        [
            top_left[0],
            top_left[1],
            bottom_right[0] - top_left[0],
            bottom_right[1] - top_left[1],
        ]
    }
}

#[cfg(test)]
mod render_size_tests {
    use super::{parse_render_size, sort_opaque_front_to_back, OpaqueDraw, RenderSize, DEFAULT_RENDER_SIZE};
    #[test]
    fn parser_accepts_only_supported_sizes_and_defaults_other_input() {
        assert_eq!(parse_render_size("960x544\n"), RenderSize { width: 960, height: 544 });
        assert_eq!(parse_render_size("720x408"), RenderSize { width: 720, height: 408 });
        assert_eq!(parse_render_size("640x368\r\n"), RenderSize { width: 640, height: 368 });
        assert_eq!(parse_render_size(""), DEFAULT_RENDER_SIZE);
        assert_eq!(parse_render_size("800x450"), DEFAULT_RENDER_SIZE);
        assert_eq!(parse_render_size("720X408"), DEFAULT_RENDER_SIZE);
    }

    #[test]
    fn maps_logical_hud_rectangle_to_720_by_408() {
        let mapped = RenderSize { width: 720, height: 408 }
            .map_hud_rect([120.0, 80.0, 240.0, 160.0], 960.0, 544.0);
        assert_eq!(mapped, [90.0, 60.0, 180.0, 120.0]);
    }
    #[test]
    fn opaque_draws_are_front_to_back_with_texture_ties_and_keep_their_ranges() {
        let mut draws: [OpaqueDraw; 5] = [
            (9.0, 7, 0, 0, 2, 6),
            (2.0, 7, 0, 2, 10, 3),
            (2.0, 3, 0, 1, 4, 9),
            (1.0, 7, 1, 0, 8, 12),
            (4.0, 3, 1, 1, 6, 3),
        ];
        sort_opaque_front_to_back(&mut draws);
        assert_eq!(draws.map(|draw| draw.0), [1.0, 2.0, 2.0, 4.0, 9.0]);
        assert_eq!(draws[1], (2.0, 3, 0, 1, 4, 9));
        assert_eq!(draws[2], (2.0, 7, 0, 2, 10, 3));
        assert_eq!(draws[0], (1.0, 7, 1, 0, 8, 12));
        assert_eq!(draws[3], (4.0, 3, 1, 1, 6, 3));
        assert_eq!(draws[4], (9.0, 7, 0, 0, 2, 6));
    }
}

// ---------------------------------------------------------------------------
// Math helpers (column-major matrices for GL)
// ---------------------------------------------------------------------------
pub(crate) type Mat4 = [f32; 16];

pub(crate) fn mat4_identity() -> Mat4 {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

pub(crate) fn mat4_perspective(fovy_deg: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fovy_deg.to_radians() / 2.0).tan();
    let mut m = [0.0f32; 16];
    m[0] = f / aspect;
    m[5] = f;
    m[10] = (far + near) / (near - far);
    m[11] = -1.0;
    m[14] = (2.0 * far * near) / (near - far);
    m
}

pub(crate) fn mat4_look_at(eye: [f32; 3], center: [f32; 3], up: [f32; 3]) -> Mat4 {
    let mut f = [
        center[0] - eye[0],
        center[1] - eye[1],
        center[2] - eye[2],
    ];
    let len = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt();
    f[0] /= len;
    f[1] /= len;
    f[2] /= len;
    // s = f × up
    let mut s = [
        f[1] * up[2] - f[2] * up[1],
        f[2] * up[0] - f[0] * up[2],
        f[0] * up[1] - f[1] * up[0],
    ];
    let sl = (s[0] * s[0] + s[1] * s[1] + s[2] * s[2]).sqrt().max(1e-8);
    s[0] /= sl;
    s[1] /= sl;
    s[2] /= sl;
    // u = s × f
    let u = [
        s[1] * f[2] - s[2] * f[1],
        s[2] * f[0] - s[0] * f[2],
        s[0] * f[1] - s[1] * f[0],
    ];
    let mut m = mat4_identity();
    m[0] = s[0];
    m[4] = s[1];
    m[8] = s[2];
    m[1] = u[0];
    m[5] = u[1];
    m[9] = u[2];
    m[2] = -f[0];
    m[6] = -f[1];
    m[10] = -f[2];
    m[12] = -(s[0] * eye[0] + s[1] * eye[1] + s[2] * eye[2]);
    m[13] = -(u[0] * eye[0] + u[1] * eye[1] + u[2] * eye[2]);
    m[14] = f[0] * eye[0] + f[1] * eye[1] + f[2] * eye[2];
    m
}

pub(crate) fn mat4_mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = [0.0f32; 16];
    for col in 0..4 {
        for row in 0..4 {
            r[col * 4 + row] = a[row] * b[col * 4]
                + a[4 + row] * b[col * 4 + 1]
                + a[8 + row] * b[col * 4 + 2]
                + a[12 + row] * b[col * 4 + 3];
        }
    }
    r
}

