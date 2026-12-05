//! c-267: moved from main.rs in the cleanup pass (no behaviour change).
#![allow(unused_imports)]
use super::*;

// ---------------------------------------------------------------------------
// FFI — vitaGL / GXM / Ctrl / Sysmem
// ---------------------------------------------------------------------------
#[link(name = "vitaGL", kind = "static")]
#[link(name = "SceGxm_stub", kind = "static")]
#[link(name = "SceDisplay_stub", kind = "static")]
#[link(name = "SceCtrl_stub", kind = "static")]
#[link(name = "ScePower_stub", kind = "static")]
#[link(name = "SceSysmem_stub", kind = "static")]
#[link(name = "SceCommonDialog_stub", kind = "static")]
#[link(name = "SceSysmodule_stub", kind = "static")]
#[link(name = "SceLibKernel_stub", kind = "static")]
extern "C" {
    // vitaGL
    pub(crate) fn vglInit(legacy_pool_size: c_int) -> u8;
    pub(crate) fn vglInitExtended(
        legacy_pool_size: c_int,
        width: c_int,
        height: c_int,
        ram_threshold: c_int,
        msaa: c_int,
    ) -> u8;
    pub(crate) fn vglSwapBuffers(has_commondialog: u8);
    pub(crate) fn vglMemFree(kind: c_int) -> usize;

    // GL 1.x / 2.0 subset
    pub(crate) fn glGetError() -> c_uint;
    pub(crate) fn glEnable(cap: c_uint);
    pub(crate) fn glDisable(cap: c_uint);
    pub(crate) fn glClearColor(r: c_float, g: c_float, b: c_float, a: c_float);
    pub(crate) fn glClear(mask: c_uint);
    pub(crate) fn glFinish();
    pub(crate) fn glViewport(x: c_int, y: c_int, w: c_int, h: c_int);
    pub(crate) fn glGenTextures(n: c_int, textures: *mut c_uint);
    pub(crate) fn glBindTexture(target: c_uint, texture: c_uint);
    pub(crate) fn glTexParameteri(target: c_uint, pname: c_uint, param: c_int);
    pub(crate) fn glCompressedTexImage2D(
        target: c_uint,
        level: c_int,
        internalformat: c_uint,
        width: c_int,
        height: c_int,
        border: c_int,
        imageSize: c_int,
        data: *const c_void,
    );
    pub(crate) fn glTexImage2D(
        target: c_uint,
        level: c_int,
        internalformat: c_int,
        width: c_int,
        height: c_int,
        border: c_int,
        format: c_uint,
        type_: c_uint,
        data: *const c_void,
    );
    pub(crate) fn glCreateShader(type_: c_uint) -> c_uint;
    pub(crate) fn glShaderSource(shader: c_uint, count: c_int, string: *const *const c_char, length: *const c_int);
    pub(crate) fn glCompileShader(shader: c_uint);
    pub(crate) fn glGetShaderiv(shader: c_uint, pname: c_uint, params: *mut c_int);
    pub(crate) fn glCreateProgram() -> c_uint;
    pub(crate) fn glAttachShader(program: c_uint, shader: c_uint);
    pub(crate) fn glLinkProgram(program: c_uint);
    pub(crate) fn glProgramBinary(program: c_uint, format: c_uint, binary: *const c_void, length: c_int);
    pub(crate) fn glGetProgramBinary(program: c_uint, buf_size: c_int, length: *mut c_int, format: *mut c_uint, binary: *mut c_void);
    pub(crate) fn glGetProgramiv(program: c_uint, pname: c_uint, params: *mut c_int);
    pub(crate) fn glUseProgram(program: c_uint);
    pub(crate) fn glGetUniformLocation(program: c_uint, name: *const c_char) -> c_int;
    pub(crate) fn glUniformMatrix4fv(location: c_int, count: c_int, transpose: u8, value: *const c_float);
    pub(crate) fn glUniform1i(location: c_int, v0: c_int);
    pub(crate) fn glUniform1f(location: c_int, v0: c_float);
    pub(crate) fn glUniform3f(location: c_int, v0: c_float, v1: c_float, v2: c_float);
    pub(crate) fn glUniform4f(location: c_int, v0: c_float, v1: c_float, v2: c_float, v3: c_float);
    pub(crate) fn glGetAttribLocation(program: c_uint, name: *const c_char) -> c_int;
    pub(crate) fn glEnableVertexAttribArray(index: c_uint);
    pub(crate) fn glDisableVertexAttribArray(index: c_uint); // c-269 (I4)
    pub(crate) fn glVertexAttribPointer(
        index: c_uint,
        size: c_int,
        type_: c_uint,
        normalized: u8,
        stride: c_int,
        pointer: *const c_void,
    );
    pub(crate) fn glDrawElements(mode: c_uint, count: c_int, type_: c_uint, indices: *const c_void);
    pub(crate) fn glReadPixels(x: c_int, y: c_int, w: c_int, h: c_int, format: c_uint, type_: c_uint, data: *mut c_void);
    pub(crate) fn glDepthFunc(func: c_uint);
    pub(crate) fn glDepthMask(flag: u8);
    pub(crate) fn glBlendFunc(sfactor: c_uint, dfactor: c_uint);
    pub(crate) fn glCullFace(mode: c_uint);
    pub(crate) fn glFrontFace(mode: c_uint);
    pub(crate) fn glGenBuffers(n: c_int, buffers: *mut c_uint);
    pub(crate) fn glBindBuffer(target: c_uint, buffer: c_uint);
    pub(crate) fn glBufferData(target: c_uint, size: isize, data: *const c_void, usage: c_uint);
    pub(crate) fn glBufferSubData(target: c_uint, offset: isize, size: isize, data: *const c_void);
    pub(crate) fn glDeleteTextures(n: c_int, textures: *const c_uint);
    pub(crate) fn glDeleteBuffers(n: c_int, buffers: *const c_uint);

    // SceCtrl
    pub(crate) fn sceCtrlPeekBufferPositive(port: c_int, pad_data: *mut SceCtrlData, count: c_int) -> c_int;
    pub(crate) fn scePowerGetArmClockFrequency() -> c_int;
    pub(crate) fn scePowerGetBusClockFrequency() -> c_int;
    pub(crate) fn scePowerGetGpuClockFrequency() -> c_int;
    pub(crate) fn scePowerGetGpuXbarClockFrequency() -> c_int;
    pub(crate) fn scePowerSetArmClockFrequency(freq: c_int) -> c_int; // c-219
    pub(crate) fn scePowerSetBusClockFrequency(freq: c_int) -> c_int;
    pub(crate) fn scePowerSetGpuClockFrequency(freq: c_int) -> c_int;
    pub(crate) fn scePowerSetGpuXbarClockFrequency(freq: c_int) -> c_int;
    pub(crate) fn sceCtrlSetSamplingMode(mode: c_uint) -> c_int;

    // SceSysmem — free memory probe
    pub(crate) fn sceKernelGetFreeMemorySize(info: *mut SceKernelFreeMemorySizeInfo) -> c_int;
}

// GL constants
pub(crate) const GL_DEPTH_TEST: c_uint = 0x0B71;
pub(crate) const GL_BLEND: c_uint = 0x0BE2;
pub(crate) const GL_CULL_FACE: c_uint = 0x0B44;
pub(crate) const GL_TEXTURE_2D: c_uint = 0x0DE1;
pub(crate) const GL_RGBA: c_uint = 0x1908;
pub(crate) const GL_UNSIGNED_BYTE: c_uint = 0x1401;
pub(crate) const GL_UNSIGNED_SHORT: c_uint = 0x1403;
pub(crate) const GL_FLOAT: c_uint = 0x1406;
pub(crate) const GL_ARRAY_BUFFER: c_uint = 0x8892;
pub(crate) const GL_ELEMENT_ARRAY_BUFFER: c_uint = 0x8893;
pub(crate) const GL_STATIC_DRAW: c_uint = 0x88E4;
pub(crate) const GL_CW: c_uint = 0x0900;
pub(crate) const GL_TRIANGLES: c_uint = 0x0004;
pub(crate) const GL_SRC_ALPHA: c_uint = 0x0302;
pub(crate) const GL_ONE_MINUS_SRC_ALPHA: c_uint = 0x0303;
/// c-040: NiAlphaProperty factor enum 0..10 → GL (ONE, ZERO, SRC_COLOR, 1-SRC_COLOR, DST_COLOR, 1-DST_COLOR, SRC_ALPHA,
/// 1-SRC_ALPHA, DST_ALPHA, 1-DST_ALPHA, SRC_ALPHA_SATURATE)
pub(crate) const NIF_TO_GL_BLEND: [c_uint; 11] = [1, 0, 0x0300, 0x0301, 0x0306, 0x0307, 0x0302, 0x0303, 0x0304, 0x0305, 0x0308];
pub(crate) const GL_LESS: c_uint = 0x0201;
pub(crate) const GL_CCW: c_uint = 0x0901;
pub(crate) const GL_BACK: c_uint = 0x0405;
pub(crate) const GL_COLOR_BUFFER_BIT: c_uint = 0x4000;
pub(crate) const GL_DEPTH_BUFFER_BIT: c_uint = 0x0100;
pub(crate) const GL_FRAGMENT_SHADER: c_uint = 0x8B30;
pub(crate) const GL_VERTEX_SHADER: c_uint = 0x8B31;
pub(crate) const GL_COMPILE_STATUS: c_uint = 0x8B81;
pub(crate) const GL_LINK_STATUS: c_uint = 0x8B82;
pub(crate) const GL_TEXTURE_MIN_FILTER: c_uint = 0x2801;
pub(crate) const GL_TEXTURE_MAG_FILTER: c_uint = 0x2800;
pub(crate) const GL_LINEAR: c_int = 0x2601;
pub(crate) const GL_TEXTURE_WRAP_S: c_uint = 0x2802;
pub(crate) const GL_TEXTURE_WRAP_T: c_uint = 0x2803;
pub(crate) const GL_LINEAR_MIPMAP_NEAREST: c_int = 0x2701;
pub(crate) const GL_REPEAT: c_int = 0x2901;
pub(crate) const GL_COMPRESSED_RGBA_S3TC_DXT1_EXT: c_uint = 0x83F1;
pub(crate) const GL_COMPRESSED_RGBA_S3TC_DXT3_EXT: c_uint = 0x83F2;
pub(crate) const GL_COMPRESSED_RGBA_S3TC_DXT5_EXT: c_uint = 0x83F3;
pub(crate) const SCE_GXM_MULTISAMPLE_NONE: c_int = 0;

#[repr(C)]
pub(crate) struct SceCtrlData {
    pub(crate) timeStamp: u64,
    pub(crate) buttons: u32,
    pub(crate) lx: u8,
    pub(crate) ly: u8,
    pub(crate) rx: u8,
    pub(crate) ry: u8,
    pub(crate) reserved: [u8; 16],
}

#[repr(C)]
pub(crate) struct SceKernelFreeMemorySizeInfo {
    pub(crate) size: c_int,         // = 16
    pub(crate) size_user: c_int,    // free USER_RW
    pub(crate) size_cdram: c_int,   // free CDRAM
    pub(crate) size_phycont: c_int, // free PHYCONT
}

// button masks
pub(crate) const SCE_CTRL_SELECT: u32 = 0x00000001;
pub(crate) const SCE_CTRL_TRIANGLE: u32 = 0x00001000;
pub(crate) const SCE_CTRL_START: u32 = 0x00000008;
pub(crate) const SCE_CTRL_LTRIGGER: u32 = 0x00000100;
pub(crate) const SCE_CTRL_RTRIGGER: u32 = 0x00000200;
pub(crate) const SCE_CTRL_CIRCLE: u32 = 0x00002000;
pub(crate) const SCE_CTRL_CROSS: u32 = 0x00004000;
pub(crate) const SCE_CTRL_SQUARE: u32 = 0x00008000;
pub(crate) const SCE_CTRL_UP: u32 = 0x00000010;
pub(crate) const SCE_CTRL_RIGHT: u32 = 0x00000020;
pub(crate) const SCE_CTRL_DOWN: u32 = 0x00000040;
pub(crate) const SCE_CTRL_LEFT: u32 = 0x00000080;
