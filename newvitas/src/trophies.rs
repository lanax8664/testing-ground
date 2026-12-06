//! Optional bridge from local New Vitas achievements to the Vita Trophy app.

#[cfg(target_os = "vita")]
mod vita {
    use crate::ime::{CommonDialogParam, COMMON_DIALOG_MAGIC, SDK_VERSION};
    use core::ffi::c_void;
    use std::sync::{mpsc, OnceLock};

    const TITLE: [u8; 12] = *b"NVTS00001\0\0\0";
    const PACK: &str = "app0:sce_sys/trophy/NVTS00001_00/TROPHY.TRP";
    const NP_TROPHY_MODULE: u16 = 0x25;
    const DIALOG_RUNNING: i32 = 1;
    const DIALOG_FINISHED: i32 = 2;
    static QUEUE: OnceLock<mpsc::Sender<i32>> = OnceLock::new();

    #[repr(C)]
    struct SetupParam {
        sdk: u32,
        common: CommonDialogParam,
        context: i32,
        options: i32,
        reserved: [u8; 128],
    }

    const _: () = assert!(core::mem::size_of::<SetupParam>() == 0xd8);

    extern "C" {
        fn sceSysmoduleLoadModule(module: u16) -> i32;
        fn sceNpTrophyInit(options: *const c_void) -> i32;
        fn sceNpTrophyTerm() -> i32;
        fn sceNpTrophyCreateContext(context: *mut i32, id: *const u8, signature: *const u8, options: u64) -> i32;
        fn sceNpTrophyDestroyContext(context: i32) -> i32;
        fn sceNpTrophyCreateHandle(handle: *mut i32) -> i32;
        fn sceNpTrophyDestroyHandle(handle: i32) -> i32;
        fn sceNpTrophySetupDialogInit(param: *const SetupParam) -> i32;
        fn sceNpTrophySetupDialogGetStatus() -> i32;
        fn sceNpTrophySetupDialogAbort() -> i32;
        fn sceNpTrophySetupDialogTerm() -> i32;
        fn sceNpTrophyGetTrophyUnlockState(context: i32, handle: i32, flags: *mut u32, count: *mut u32) -> i32;
        fn sceNpTrophyUnlockTrophy(context: i32, handle: i32, trophy: i32, platinum: *mut i32) -> i32;
    }

    struct Service { context: i32, handle: i32 }

    impl Drop for Service {
        fn drop(&mut self) {
            unsafe {
                if self.handle >= 0 { sceNpTrophyDestroyHandle(self.handle); }
                if self.context >= 0 { sceNpTrophyDestroyContext(self.context); }
                sceNpTrophyTerm();
            }
        }
    }

    fn check(result: i32, step: &str) -> Result<(), String> {
        if result < 0 { Err(format!("{step} 0x{:08X}", result as u32)) } else { Ok(()) }
    }

    fn setup_dialog(context: i32) -> Result<(), String> {
        let mut param = SetupParam {
            sdk: SDK_VERSION,
            common: CommonDialogParam {
                infobar: core::ptr::null_mut(), bg_color: core::ptr::null_mut(),
                dimmer_color: core::ptr::null_mut(), reserved: [0; 60], magic: 0,
            },
            context, options: 0, reserved: [0; 128],
        };
        param.common.magic = COMMON_DIALOG_MAGIC.wrapping_add(&param.common as *const _ as u32);
        unsafe {
            check(sceNpTrophySetupDialogInit(&param), "setup dialog")?;
            let deadline = crate::now_us() + 12_000_000;
            let mut status = sceNpTrophySetupDialogGetStatus();
            while status == DIALOG_RUNNING && crate::now_us() < deadline {
                crate::gfx::draw_placeholder(0);
                crate::sys::vglSwapBuffers(1);
                status = sceNpTrophySetupDialogGetStatus();
            }
            if status == DIALOG_RUNNING {
                sceNpTrophySetupDialogAbort();
            }
            let terminated = sceNpTrophySetupDialogTerm();
            if status != DIALOG_FINISHED {
                return Err(format!("setup dialog stopped at status {status}"));
            }
            check(terminated, "setup dialog termination")
        }
    }

    fn open() -> Result<Service, String> {
        unsafe {
            check(sceSysmoduleLoadModule(NP_TROPHY_MODULE), "load trophy module")?;
            check(sceNpTrophyInit(core::ptr::null()), "initialize")?;
        }
        let mut service = Service { context: -1, handle: -1 };
        // Development signature header convention for unsigned homebrew sets.
        let mut signature = [0u8; 160];
        signature[..6].copy_from_slice(&[0xb9, 0xdd, 0xe1, 0x3b, 1, 0]);
        unsafe {
            check(sceNpTrophyCreateContext(&mut service.context, TITLE.as_ptr(), signature.as_ptr(), 0), "create context")?;
        }
        setup_dialog(service.context)?;
        Ok(service)
    }

    fn run(mut service: Service, requests: mpsc::Receiver<i32>) -> Result<(), String> {
        let mut flags = [0u32; 4];
        let mut count = 0;
        unsafe {
            check(sceNpTrophyCreateHandle(&mut service.handle), "create handle")?;
            check(sceNpTrophyGetTrophyUnlockState(service.context, service.handle, flags.as_mut_ptr(), &mut count), "read unlock state")?;
        }
        if count != 76 {
            return Err(format!("expected 76 trophies, system returned {count}"));
        }
        crate::info!("Vita trophies: ready, {count} trophies");
        for id in requests {
            let (word, mask) = (id as usize / 32, 1u32 << (id % 32));
            if flags[word] & mask != 0 { continue; }
            flags[word] |= mask; // One attempt per session. The system is queried again next boot.
            let mut platinum = -1;
            let result = unsafe { sceNpTrophyUnlockTrophy(service.context, service.handle, id, &mut platinum) };
            match check(result, "unlock") {
                Ok(()) => crate::info!("Vita trophy {id:03} unlocked (platinum {platinum})"),
                Err(error) => crate::warn!("Vita trophy {id:03}: {error}"),
            }
        }
        Ok(())
    }

    pub fn start() {
        if !std::path::Path::new(PACK).is_file() { return; }
        let service = match open() {
            Ok(service) => service,
            Err(error) => {
                crate::warn!("Vita trophies unavailable: {error}");
                return;
            }
        };
        let (tx, rx) = mpsc::channel();
        let worker = std::thread::Builder::new().name("nv_trophy".into()).stack_size(256 * 1024).spawn(move || {
            if let Err(error) = run(service, rx) {
                crate::warn!("Vita trophies unavailable: {error}");
            }
        });
        match worker {
            Ok(_) => { let _ = QUEUE.set(tx); }
            Err(error) => crate::warn!("Vita trophies unavailable: {error}"),
        }
    }

    pub fn award(id: i32) {
        if let Some(queue) = QUEUE.get().filter(|_| (1..=75).contains(&id)) {
            let _ = queue.send(id);
        }
    }
}

#[cfg(target_os = "vita")]
pub use vita::{award, start};

#[cfg(not(target_os = "vita"))]
pub fn start() {}

#[cfg(not(target_os = "vita"))]
pub fn award(_: i32) {}
