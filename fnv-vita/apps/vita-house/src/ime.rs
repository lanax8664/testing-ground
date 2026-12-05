//! Safe owner for the Vita system IME dialog.
//!
//! The IME API takes pointers to UTF-16 buffers which must remain valid while
//! the dialog is open. This wrapper owns those buffers and terminates an open
//! dialog before releasing them. `poll` also lets vitaGL update the
//! SceCommonDialog overlay by swapping with its CommonDialog flag enabled.

use super::vglSwapBuffers;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};

const SCE_SYSMODULE_IME: u32 = 0x0011;
const SCE_IME_DIALOG_ERROR_PARAM: i32 = 0x8010_2001u32 as i32;
const SCE_IME_DIALOG_MAX_TITLE_LENGTH: usize = 128;
const SCE_IME_DIALOG_MAX_TEXT_LENGTH: u32 = 2048;
const SCE_IME_DIALOG_DIALOG_MODE_WITH_CANCEL: u32 = 1;
const SCE_IME_DIALOG_BUTTON_CLOSE: i32 = 1;
const SCE_IME_DIALOG_BUTTON_ENTER: i32 = 2;
const SCE_COMMON_DIALOG_STATUS_RUNNING: i32 = 1;
const SCE_COMMON_DIALOG_STATUS_FINISHED: i32 = 2;
const SCE_COMMON_DIALOG_MAGIC_NUMBER: u32 = 0xC0D1_A109;
const PSP2_SDK_VERSION: u32 = 0x0357_0011;
const GL_TRUE: u8 = 1;

#[repr(C)]
struct SceCommonDialogParam {
    infobar_param: *mut c_void,
    bg_color: *mut c_void,
    dimmer_color: *mut c_void,
    reserved: [u8; 60],
    magic: u32,
}

/// Field order and sizes follow VitaSDK `psp2/ime_dialog.h` exactly.
#[repr(C)]
struct SceImeDialogParam {
    sdk_version: u32,
    input_method: u32,
    supported_languages: u64,
    languages_forced: i32,
    type_: u32,
    option: u32,
    filter: Option<unsafe extern "C" fn(
        out_text: *mut u16,
        out_text_length: *mut u32,
        src_text: *const u16,
        src_text_length: u32,
    ) -> i32>,
    dialog_mode: u32,
    text_box_mode: u32,
    title: *const u16,
    max_text_length: u32,
    initial_text: *mut u16,
    input_text_buffer: *mut u16,
    common_param: SceCommonDialogParam,
    enter_label: u8,
    reserved: [i8; 35],
}

#[repr(C)]
struct SceImeDialogResult {
    result: i32,
    button: i32,
    reserved: [i8; 28],
}

// Vita is a 32-bit target. Keep the SDK's ABI sizes checked at compile time.
#[cfg(target_pointer_width = "32")]
const _: [(); 0xA8] = [(); size_of::<SceImeDialogParam>()];
const _: [(); 0x24] = [(); size_of::<SceImeDialogResult>()];

#[link(name = "SceIme_stub", kind = "static")]
extern "C" {
    fn sceImeDialogInit(param: *const SceImeDialogParam) -> i32;
    fn sceImeDialogGetStatus() -> i32;
    fn sceImeDialogGetResult(result: *mut SceImeDialogResult) -> i32;
    fn sceImeDialogAbort() -> i32;
    fn sceImeDialogTerm() -> i32;
}

// SceSysmodule_stub is already linked by vita_ffi.rs in this application.
extern "C" {
    fn sceSysmoduleLoadModule(module_id: u32) -> i32;
    fn sceSysmoduleUnloadModule(module_id: u32) -> i32;
    fn sceSysmoduleIsLoaded(module_id: u32) -> i32;
}

/// Result of polling the system keyboard.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImeState {
    /// The keyboard is still open; the caller should keep polling.
    Running,
    /// The player accepted the entered text.
    Done(String),
    /// The player closed/cancelled the keyboard, or the native result failed.
    Cancelled,
}

/// Owns the system IME dialog and the UTF-16 storage passed to VitaOS.
pub struct ImeDialog {
    // These Vec allocations are passed to VitaOS and must not be dropped while
    // the native dialog is active. The underscore fields are intentionally
    // retained only for their ownership/lifetime.
    _title_utf16: Vec<u16>,
    _initial_utf16: Vec<u16>,
    input_text_buffer: Vec<u16>,
    active: bool,
    owns_module: bool,
    terminal_state: Option<ImeState>,
}

impl ImeDialog {
    /// Open the Vita system keyboard.
    ///
    /// `max_len` is the maximum UTF-16 code-unit count accepted by the native
    /// dialog. Values outside VitaSDK's supported 1..=2048 range are rejected
    /// with `SCE_IME_DIALOG_ERROR_PARAM`.
    pub fn open(title: &str, initial: &str, max_len: u32) -> Result<Self, i32> {
        if max_len == 0 || max_len > SCE_IME_DIALOG_MAX_TEXT_LENGTH {
            return Err(SCE_IME_DIALOG_ERROR_PARAM);
        }

        // The sysmodule API reports 0 both when loading succeeds and when the
        // module was already present. Only unload it later when it was absent
        // before this wrapper acquired it.
        let was_loaded = unsafe { sceSysmoduleIsLoaded(SCE_SYSMODULE_IME) } >= 0;
        let load_result = unsafe { sceSysmoduleLoadModule(SCE_SYSMODULE_IME) };
        if load_result < 0 {
            return Err(load_result);
        }
        let owns_module = !was_loaded;

        let mut title_utf16 = utf16z_bounded(title, SCE_IME_DIALOG_MAX_TITLE_LENGTH - 1);
        let mut initial_utf16 = utf16z_bounded(initial, max_len as usize);
        let mut input_text_buffer = vec![0u16; max_len as usize + 1];

        // sceImeDialogParamInit is `static inline` in VitaSDK, not an exported
        // function. Reproduce its zero-fill, SDK version and common magic.
        let mut param: SceImeDialogParam = unsafe { zeroed() };
        param.sdk_version = PSP2_SDK_VERSION;
        param.dialog_mode = SCE_IME_DIALOG_DIALOG_MODE_WITH_CANCEL;
        param.max_text_length = max_len;
        param.title = title_utf16.as_ptr();
        param.initial_text = initial_utf16.as_mut_ptr();
        param.input_text_buffer = input_text_buffer.as_mut_ptr();
        let common_param_address =
            (&param.common_param as *const SceCommonDialogParam as usize) as u32;
        param.common_param.magic =
            SCE_COMMON_DIALOG_MAGIC_NUMBER.wrapping_add(common_param_address);

        let init_result = unsafe { sceImeDialogInit(&param) };
        if init_result < 0 {
            if owns_module {
                unsafe { sceSysmoduleUnloadModule(SCE_SYSMODULE_IME) };
            }
            return Err(init_result);
        }

        Ok(Self {
            _title_utf16: title_utf16,
            _initial_utf16: initial_utf16,
            input_text_buffer,
            active: true,
            owns_module,
            terminal_state: None,
        })
    }

    /// Poll the native dialog once. While it is running, `vglSwapBuffers(1)`
    /// advances vitaGL's SceCommonDialog update path and presents its overlay.
    pub fn poll(&mut self) -> ImeState {
        if let Some(state) = &self.terminal_state {
            return state.clone();
        }

        let status = unsafe { sceImeDialogGetStatus() };
        match status {
            SCE_COMMON_DIALOG_STATUS_RUNNING => {
                unsafe { vglSwapBuffers(GL_TRUE) };
                ImeState::Running
            }
            SCE_COMMON_DIALOG_STATUS_FINISHED => {
                let mut result: SceImeDialogResult = unsafe { zeroed() };
                let result_rc = unsafe { sceImeDialogGetResult(&mut result) };
                let state = if result_rc >= 0 && result.button == SCE_IME_DIALOG_BUTTON_ENTER {
                    let end = self
                        .input_text_buffer
                        .iter()
                        .position(|&unit| unit == 0)
                        .unwrap_or(self.input_text_buffer.len());
                    ImeState::Done(String::from_utf16_lossy(&self.input_text_buffer[..end]))
                } else {
                    ImeState::Cancelled
                };
                self.close_native(false);
                self.terminal_state = Some(state.clone());
                state
            }
            // NONE or an unexpected status means there is no usable active
            // dialog. Do not leave an IME module/dialog resource behind.
            _ => {
                self.close_native(false);
                self.terminal_state = Some(ImeState::Cancelled);
                ImeState::Cancelled
            }
        }
    }

    fn close_native(&mut self, abort: bool) {
        if self.active {
            unsafe {
                if abort {
                    sceImeDialogAbort();
                }
                sceImeDialogTerm();
            }
            self.active = false;
        }
        if self.owns_module {
            unsafe { sceSysmoduleUnloadModule(SCE_SYSMODULE_IME) };
            self.owns_module = false;
        }
    }
}

impl Drop for ImeDialog {
    fn drop(&mut self) {
        // If the caller drops the wrapper before polling completion, request
        // native cancellation and then terminate the dialog before freeing the
        // buffers whose pointers were passed to VitaOS.
        self.close_native(true);
    }
}

/// Encode without splitting a supplementary-plane character's surrogate pair.
fn utf16z_bounded(text: &str, max_units: usize) -> Vec<u16> {
    let mut out = Vec::with_capacity(max_units.min(128) + 1);
    for ch in text.chars() {
        let mut encoded = [0u16; 2];
        let units = ch.encode_utf16(&mut encoded);
        if out.len() + units.len() > max_units {
            break;
        }
        out.extend_from_slice(units);
    }
    out.push(0);
    out
}
