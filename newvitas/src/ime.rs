//! The Vita's own keyboard (the system's IME dialog, `sceImeDialog`) for typing text: the
//! player's name in the opening (NVForever's name menu, 1051). The dialog draws itself over
//! the frame while it runs: vitaGL updates it when its swap is told a common dialog is up
//! ([`dialog_up`], `crate::gfx::present`); vitaGL leaves the common dialogs' memory free
//! (`crate::gfx`, no common-dialog pool).
//!
//! Layouts as the VitaSDK's `psp2/ime_dialog.h` and `psp2/common_dialog.h` give them
//! (`SceImeDialogParam` 0xA8 bytes, `SceCommonDialogParam` 0x4C, `SceImeDialogResult` 0x24).

use std::sync::atomic::{AtomicBool, Ordering};

static UP: AtomicBool = AtomicBool::new(false);

#[cfg(target_os = "vita")]
pub(crate) use ffi::{CommonDialogParam, MAGIC as COMMON_DIALOG_MAGIC, SDK_VERSION};

/// Whether a system dialog is on screen (the swap then runs the common dialogs' update).
pub fn dialog_up() -> bool {
    UP.load(Ordering::Relaxed)
}

/// Longest text the dialog takes here.
pub const MAX: usize = 64;

#[cfg(target_os = "vita")]
mod ffi {
    #[repr(C)]
    pub struct CommonDialogParam {
        pub infobar: *mut core::ffi::c_void,
        pub bg_color: *mut core::ffi::c_void,
        pub dimmer_color: *mut core::ffi::c_void,
        pub reserved: [u8; 60],
        pub magic: u32,
    }

    #[repr(C)]
    pub struct ImeDialogParam {
        pub sdk_version: u32,
        pub input_method: u32,
        pub supported_languages: u64,
        pub languages_forced: i32,
        pub ty: u32,
        pub option: u32,
        pub filter: *mut core::ffi::c_void,
        pub dialog_mode: u32,
        pub text_box_mode: u32,
        pub title: *const u16,
        pub max_text_length: u32,
        pub initial_text: *mut u16,
        pub input_text_buffer: *mut u16,
        pub common: CommonDialogParam,
        pub enter_label: u8,
        pub reserved: [u8; 35],
    }

    #[repr(C)]
    #[derive(Default)]
    pub struct ImeDialogResult {
        pub result: i32,
        pub button: i32,
        pub reserved: [u8; 28],
    }

    extern "C" {
        pub fn sceImeDialogInit(param: *const ImeDialogParam) -> i32;
        pub fn sceImeDialogGetStatus() -> i32;
        pub fn sceImeDialogGetResult(result: *mut ImeDialogResult) -> i32;
        pub fn sceImeDialogTerm() -> i32;
    }

    pub const SDK_VERSION: u32 = 0x0357_0011;
    pub const MAGIC: u32 = 0xC0D1_A109;
    pub const LANGUAGE_ENGLISH: u64 = 0x4;
    pub const TYPE_BASIC_LATIN: u32 = 1;
    pub const OPTION_NO_ASSISTANCE: u32 = 0x4;
    pub const MODE_WITH_CANCEL: u32 = 1;
    pub const STATUS_FINISHED: i32 = 2;
    pub const BUTTON_CLOSE: i32 = 1;
}

/// A keyboard on screen. Its title, text and the parameters stay where the system reads
/// them until it is done (boxed: they do not move).
pub struct Ime {
    #[cfg(target_os = "vita")]
    param: Box<ffi::ImeDialogParam>,
    #[allow(dead_code)]
    title: Box<[u16]>,
    #[allow(dead_code)]
    initial: Box<[u16]>,
    buffer: Box<[u16]>,
}

fn utf16(s: &str, room: usize) -> Box<[u16]> {
    let mut v: Vec<u16> = s.encode_utf16().take(room).collect();
    v.resize(room + 1, 0);
    v.into_boxed_slice()
}

impl Ime {
    /// Opens the keyboard titled `title` with `initial` typed, at most `max` characters;
    /// None (logged) when the system refuses it.
    #[cfg(target_os = "vita")]
    pub fn open(title: &str, initial: &str, max: usize) -> Option<Ime> {
        let max = max.clamp(1, MAX);
        let title = utf16(title, 127);
        let mut initial = utf16(initial, max);
        let mut buffer = utf16("", max);
        let mut param = Box::new(ffi::ImeDialogParam {
            sdk_version: ffi::SDK_VERSION,
            input_method: 0,
            supported_languages: ffi::LANGUAGE_ENGLISH,
            languages_forced: 0,
            ty: ffi::TYPE_BASIC_LATIN,
            option: ffi::OPTION_NO_ASSISTANCE,
            filter: core::ptr::null_mut(),
            dialog_mode: ffi::MODE_WITH_CANCEL,
            text_box_mode: 0,
            title: title.as_ptr(),
            max_text_length: max as u32,
            initial_text: initial.as_mut_ptr(),
            input_text_buffer: buffer.as_mut_ptr(),
            common: ffi::CommonDialogParam { infobar: core::ptr::null_mut(), bg_color: core::ptr::null_mut(), dimmer_color: core::ptr::null_mut(), reserved: [0; 60], magic: 0 },
            enter_label: 0,
            reserved: [0; 35],
        });
        // The common dialogs' magic: the number plus where the common part lies
        // (`_sceCommonDialogSetMagicNumber`).
        let at = &param.common as *const ffi::CommonDialogParam as u32;
        param.common.magic = ffi::MAGIC.wrapping_add(at);
        let r = unsafe { ffi::sceImeDialogInit(&*param) };
        if r < 0 {
            crate::warn!("Keyboard: the system's would not open ({:#x})", r as u32);
            return None;
        }
        UP.store(true, Ordering::Relaxed);
        crate::info!("Keyboard: the system's is open");
        Some(Ime { param, title, initial, buffer })
    }

    #[cfg(not(target_os = "vita"))]
    pub fn open(_title: &str, _initial: &str, _max: usize) -> Option<Ime> {
        None
    }

    /// None while the player types; then Some(the text entered), or Some(None) when they
    /// closed it without entering.
    #[cfg(target_os = "vita")]
    pub fn poll(&mut self) -> Option<Option<String>> {
        let _ = &self.param;
        if unsafe { ffi::sceImeDialogGetStatus() } != ffi::STATUS_FINISHED {
            return None;
        }
        let mut res = ffi::ImeDialogResult::default();
        let got = unsafe { ffi::sceImeDialogGetResult(&mut res) };
        unsafe {
            ffi::sceImeDialogTerm();
        }
        UP.store(false, Ordering::Relaxed);
        let end = self.buffer.iter().position(|&c| c == 0).unwrap_or(self.buffer.len());
        let text = String::from_utf16_lossy(&self.buffer[..end]);
        crate::info!("Keyboard: done (result {got:#x}, button {}, {} characters typed)", res.button, text.chars().count());
        // Closed with its close button: nothing taken. Any other end with text in the box
        // takes it (the button read 0 on some firmwares' Enter is not counted on).
        if res.button == ffi::BUTTON_CLOSE || text.trim().is_empty() {
            return Some(None);
        }
        Some(Some(text))
    }

    #[cfg(not(target_os = "vita"))]
    pub fn poll(&mut self) -> Option<Option<String>> {
        let _ = (&self.title, &self.initial, &self.buffer);
        Some(None)
    }
}
