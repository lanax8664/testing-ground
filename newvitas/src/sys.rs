//! The few PS Vita system calls and vitaGL entry points the engine uses, declared by hand.
//! Signatures follow vita-headers and vitaGL.h.
#![allow(non_snake_case, non_camel_case_types, dead_code)]

use core::ffi::{c_char, c_int, c_uint, c_void};

pub type SceUID = c_int;

#[cfg(target_os = "vita")]
pub fn system_language() -> i32 {
    extern "C" {
        fn sceAppUtilInit(init: *mut u32, boot: *mut u32) -> i32;
        fn sceAppUtilShutdown() -> i32;
        fn sceAppUtilSystemParamGetInt(param: u32, value: *mut i32) -> i32;
    }
    // VitaSDK SceAppUtilInitParam and SceAppUtilBootParam (64 and 40 bytes).
    let (mut init, mut boot) = ([0u32; 16], [0u32; 10]);
    let mut language = 1;
    unsafe {
        let initialized_here = sceAppUtilInit(init.as_mut_ptr(), boot.as_mut_ptr()) == 0;
        let result = sceAppUtilSystemParamGetInt(1, &mut language); // SCE_SYSTEM_PARAM_ID_LANG
        if initialized_here {
            sceAppUtilShutdown();
        }
        if result < 0 { 1 } else { language }
    }
}

#[cfg(not(target_os = "vita"))]
pub fn system_language() -> i32 { 1 }

/// Whether the app was started from the LiveArea's Mods button (its target `psla:-mods`
/// starts the app with that parameter, as GTA SA Vita's configuration button does); true
/// once only, the first time it is asked.
#[cfg(target_os = "vita")]
pub fn take_mods_request() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ASKED: AtomicBool = AtomicBool::new(false);
    if ASKED.swap(true, Ordering::AcqRel) {
        return false;
    }
    extern "C" {
        fn sceAppMgrGetAppParam(param: *mut c_char) -> c_int;
    }
    let mut buf = [0u8; 1024];
    let r = unsafe { sceAppMgrGetAppParam(buf.as_mut_ptr() as *mut c_char) };
    if r < 0 {
        return false;
    }
    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
    let param = String::from_utf8_lossy(&buf[..end]);
    crate::info!("App parameter: {param:?}");
    param.contains("-mods")
}

#[cfg(not(target_os = "vita"))]
pub fn take_mods_request() -> bool {
    false
}

pub const SCE_KERNEL_MEMBLOCK_TYPE_USER_RW: c_uint = 0x0c20_d060;
pub const SCE_KERNEL_CPU_MASK_USER_0: c_int = 0x0001_0000;
pub const SCE_KERNEL_CPU_MASK_USER_1: c_int = 0x0002_0000;
pub const SCE_KERNEL_CPU_MASK_USER_2: c_int = 0x0004_0000;
/// Fourth core: only usable with CapUnlocker.
pub const SCE_KERNEL_CPU_MASK_USER_3: c_int = 0x0008_0000;

pub const SCE_CTRL_MODE_ANALOG: c_uint = 1;
pub const SCE_CTRL_MODE_ANALOG_WIDE: c_uint = 2;
pub const SCE_CTRL_START: c_uint = 0x0000_0008;
pub const SCE_CTRL_INTERCEPTED: c_uint = 0x0001_0000;

pub const GL_DEPTH_BUFFER_BIT: c_uint = 0x0000_0100;
pub const GL_COLOR_BUFFER_BIT: c_uint = 0x0000_4000;

/// vglMemType
pub const VGL_MEM_VRAM: c_uint = 0;
pub const VGL_MEM_RAM: c_uint = 1;
/// Physically contiguous main RAM (VGL_MEM_PHYCONT in current vitaGL).
pub const VGL_MEM_SLOW: c_uint = 2;
pub const SCE_GXM_MULTISAMPLE_NONE: c_uint = 0;

#[repr(C)]
#[derive(Default)]
pub struct SceKernelFreeMemorySizeInfo {
    pub size: c_int,
    pub size_user: c_int,
    pub size_cdram: c_int,
    pub size_phycont: c_int,
}

/// Front touch panel [documented: VitaSDK touch.h].
pub const SCE_TOUCH_PORT_FRONT: c_uint = 0;
pub const SCE_TOUCH_PORT_BACK: c_uint = 1;
pub const SCE_TOUCH_SAMPLING_STATE_START: c_uint = 1;

#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SceTouchReport {
    pub id: u8,
    pub force: u8,
    pub x: u16,
    pub y: u16,
    pub reserved: [u8; 8],
    pub info: u16,
}

#[repr(C)]
#[derive(Default)]
pub struct SceTouchData {
    pub time_stamp: u64,
    pub status: u32,
    pub report_num: u32,
    pub report: [SceTouchReport; 8],
}

/// SceFVector3 [documented: vita-headers psp2/types.h].
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct SceFVector3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

/// The motion sensor's state [documented: vita-headers psp2/motion.h, `SceMotionState`,
/// asserted 0xF8 bytes there]. `angular_velocity` is in radians a second [documented:
/// Vita3K's `get_gyroscope` scales its revolutions a second by 2π for it]; the axes are
/// the device's: x to the right, y up the screen, z out of it toward the player.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct SceMotionState {
    pub timestamp: c_uint,
    pub acceleration: SceFVector3,
    pub angular_velocity: SceFVector3,
    pub reserved1: [u8; 12],
    pub device_quat: [f32; 4],
    pub rotation_matrix: [f32; 16],
    pub ned_matrix: [f32; 16],
    pub reserved2: [u8; 4],
    pub basic_orientation: SceFVector3,
    pub host_timestamp: u64,
    pub reserved3: [u8; 36],
    pub mag_field_stability: u8,
    pub unknown: u8,
    pub reserved4: [u8; 2],
}

const _: () = assert!(core::mem::size_of::<SceMotionState>() == 0xF8);

#[repr(C)]
#[derive(Default)]
pub struct SceCtrlData {
    pub time_stamp: u64,
    pub buttons: c_uint,
    pub lx: u8,
    pub ly: u8,
    pub rx: u8,
    pub ry: u8,
    pub pressure: [u8; 12],
    pub reserved: [u8; 4],
}

/// newlib's mallinfo (every field is size_t).
#[repr(C)]
#[derive(Default)]
pub struct MallInfo {
    pub arena: usize,
    pub ordblks: usize,
    pub smblks: usize,
    pub hblks: usize,
    pub hblkhd: usize,
    pub usmblks: usize,
    pub fsmblks: usize,
    pub uordblks: usize,
    pub fordblks: usize,
    pub keepcost: usize,
}

extern "C" {
    // Memory
    pub fn sceKernelGetFreeMemorySize(info: *mut SceKernelFreeMemorySizeInfo) -> c_int;
    /// Provided by the DMR kernel plugin's patch; the stub is in SceAppMgr_stub.
    pub fn sceAppMgrGrowMemory(size: c_uint, kill_mini_apps: c_int) -> c_int;
    /// Ends this process and starts `path` in its place (the app again, to load a save).
    pub fn sceAppMgrLoadExec(path: *const c_char, argv: *const *const c_char, opt: *const c_void) -> c_int;
    pub fn sceKernelAllocMemBlock(name: *const c_char, ty: c_uint, size: c_uint, opt: *mut c_void) -> SceUID;
    pub fn sceKernelGetMemBlockBase(uid: SceUID, base: *mut *mut c_void) -> c_int;
    pub fn sceKernelFreeMemBlock(uid: SceUID) -> c_int;
    pub fn mallinfo() -> MallInfo;

    // Power
    pub fn scePowerGetArmClockFrequency() -> c_int;
    pub fn scePowerGetBusClockFrequency() -> c_int;
    pub fn scePowerGetGpuClockFrequency() -> c_int;
    pub fn scePowerGetGpuXbarClockFrequency() -> c_int;

    // Threads and cores
    pub fn sceKernelGetThreadId() -> SceUID;
    pub fn sceKernelChangeThreadCpuAffinityMask(thid: SceUID, mask: c_int) -> c_int;
    pub fn sceKernelGetCpuId() -> c_int;
    pub fn sceKernelDelayThread(usec: c_uint) -> c_int;
    pub fn sceKernelGetProcessTimeWide() -> u64;
    /// Ends the process at once (std::process::exit hangs while vitaGL's splash thread runs).
    pub fn sceKernelExitProcess(res: c_int) -> c_int;

    pub fn sceKernelChangeThreadPriority(thid: SceUID, priority: c_int) -> c_int;

    // Audio
    pub fn sceAudioOutOpenPort(port_type: c_int, len: c_int, freq: c_int, mode: c_int) -> c_int;
    pub fn sceAudioOutOutput(port: c_int, buf: *const c_void) -> c_int;

    // Debug output (picked up by catlog / vita-agent-use)
    pub fn sceClibPrintf(fmt: *const c_char, ...) -> c_int;

    // Input
    pub fn sceTouchSetSamplingState(port: c_uint, state: c_uint) -> c_int;
    pub fn sceTouchPeek(port: c_uint, data: *mut SceTouchData, count: c_uint) -> c_int;
    pub fn sceCtrlSetSamplingMode(mode: c_uint) -> c_int;
    pub fn sceCtrlPeekBufferPositive(port: c_int, data: *mut SceCtrlData, count: c_int) -> c_int;
    /// The extended read: L1/R1 (0x400/0x800), L3/R3 (0x2/0x4) besides the Vita's own buttons,
    /// and the external pads' ports 1-4 (a DualShock through a Bluetooth plugin) [documented:
    /// VitaSDK ctrl.h].
    pub fn sceCtrlPeekBufferPositiveExt2(port: c_int, data: *mut SceCtrlData, count: c_int) -> c_int;

    // Motion sensor (SceMotion_stub)
    pub fn sceMotionStartSampling() -> c_int;
    pub fn sceMotionStopSampling() -> c_int;
    pub fn sceMotionMagnetometerOff() -> c_int;
    pub fn sceMotionSetGyroBiasCorrection(on: c_int) -> c_int;
    pub fn sceMotionSetDeadband(on: c_int) -> c_int;
    pub fn sceMotionGetState(state: *mut SceMotionState) -> c_int;

    // vitaGL
    pub fn vglSetupGarbageCollector(priority: c_int, affinity: c_int);
    pub fn vglSetCircularPoolSize(size: c_uint);
    pub fn vglInitWithCustomSizes(
        legacy_pool_size: c_int,
        width: c_int,
        height: c_int,
        ram_pool_size: c_int,
        cdram_pool_size: c_int,
        phycont_pool_size: c_int,
        cdlg_pool_size: c_int,
        msaa: c_uint,
    ) -> u8;
    /// Starts sceGxm, then sizes each pool as (free memory - threshold). Returns true only on a
    /// resolution fallback, not on success.
    pub fn vglInitWithCustomThreshold(
        legacy_pool_size: c_int,
        width: c_int,
        height: c_int,
        ram_threshold: c_int,
        cdram_threshold: c_int,
        phycont_threshold: c_int,
        cdlg_threshold: c_int,
        msaa: c_uint,
    ) -> u8;
    pub fn vglMemTotal(ty: c_uint) -> usize;
    pub fn eglSwapInterval(display: *mut c_void, interval: c_int) -> c_uint;
    pub fn vglSwapBuffers(has_commondialog: u8);
    pub fn vglGetProcAddress(name: *const c_char) -> *mut c_void;
    pub fn vglMemFree(ty: c_uint) -> usize;
    pub fn glClearColor(r: f32, g: f32, b: f32, a: f32);
    pub fn glClear(mask: c_uint);
}

extern "C" {
    fn __errno() -> *mut i32;
}

/// `readlink` for Rust's std (`std::fs::read_link`, reached through NVForever's game layer):
/// newlib on the Vita has none, and the Vita's file systems have no symbolic links, so it
/// fails with ENOSYS [documented: newlib's errno.h, ENOSYS 88].
#[no_mangle]
pub extern "C" fn readlink(_path: *const c_char, _buf: *mut c_char, _size: usize) -> isize {
    unsafe { *__errno() = 88 };
    -1
}

// vitaGL's boot splash (the turning logo) left out: it starts from `vglInit` through
// `invoke_splashscreen` and lives in its own object of libvitaGL.a (`splashscreen.o`).
// Defining here the four symbols the rest of vitaGL takes from that object (checked with
// nm: `invoke_splashscreen` from vgl.o; `clear_splashscreen`, `is_splashscreen_active` and
// `splash_mutex` from gxm.o) means the linker never pulls it in: no splash, the library
// left as installed. `is_splashscreen_active` stays false, so gxm never waits on it.
#[no_mangle]
pub static mut is_splashscreen_active: u8 = 0;
#[no_mangle]
pub static mut splash_mutex: [i32; 2] = [0; 2];
#[no_mangle]
pub extern "C" fn invoke_splashscreen() {}
#[no_mangle]
pub extern "C" fn clear_splashscreen() {}
