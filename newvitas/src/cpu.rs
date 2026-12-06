//! Clocks and cores. The app only reads clocks; the overclock is the user's to set.

use crate::config;
use crate::sys;

pub fn core_mask(core: usize) -> i32 {
    match core {
        0 => sys::SCE_KERNEL_CPU_MASK_USER_0,
        1 => sys::SCE_KERNEL_CPU_MASK_USER_1,
        2 => sys::SCE_KERNEL_CPU_MASK_USER_2,
        _ => sys::SCE_KERNEL_CPU_MASK_USER_3,
    }
}

/// Pins the calling thread to one core. False when the kernel refuses (core 3 without CapUnlocker).
pub fn pin_current_thread(core: usize) -> bool {
    unsafe { sys::sceKernelChangeThreadCpuAffinityMask(sys::sceKernelGetThreadId(), core_mask(core)) >= 0 }
}

pub fn current_core() -> usize {
    (unsafe { sys::sceKernelGetCpuId() } & 3) as usize
}

pub fn report_clocks() {
    let (arm, bus, gpu, xbar) = unsafe {
        (
            sys::scePowerGetArmClockFrequency(),
            sys::scePowerGetBusClockFrequency(),
            sys::scePowerGetGpuClockFrequency(),
            sys::scePowerGetGpuXbarClockFrequency(),
        )
    };
    // scePowerGetGpuClockFrequency reads 0 from a game app on 3.65 [observed on the user's Vita].
    let gpu_text = if gpu > 0 { format!("{gpu} MHz") } else { "not reported".to_string() };
    crate::info!("Clocks: CPU {arm} MHz, bus {bus} MHz, GPU {gpu_text}, GPU xbar {xbar} MHz");
    if arm < config::EXPECTED_ARM_MHZ {
        // scePower does not see PSVshell's overclock (observed), so this is a reminder, not proof.
        crate::warn!(
            "scePower reports CPU {arm} MHz. If you have not, set the overclock yourself in PSVshell \
             (444/222/222/166 or {}/222); it raises heat and wear. PSVshell's clocks do not show here.",
            config::EXPECTED_ARM_MHZ
        );
    }
    if gpu > 0 && gpu < config::EXPECTED_GPU_MHZ {
        crate::perf!(GpuBound, "GPU at {gpu} MHz, below the {} MHz target (PSVshell).", config::EXPECTED_GPU_MHZ);
    }
}

/// Runs a short thread pinned to core 3. True when CapUnlocker lets it run there.
pub fn probe_core3() -> bool {
    let result = std::thread::Builder::new()
        .name("nv_core3_probe".into())
        .stack_size(64 * 1024)
        .spawn(|| {
            if !pin_current_thread(3) {
                return Err("affinity refused");
            }
            unsafe { sys::sceKernelDelayThread(1000) }; // let the scheduler move it
            if current_core() == 3 { Ok(()) } else { Err("ran elsewhere") }
        })
        .map(|h| h.join().unwrap_or(Err("panicked")));
    match result {
        Ok(Ok(())) => {
            crate::info!("Core 3: available (CapUnlocker active)");
            true
        }
        Ok(Err(why)) => {
            crate::warn!("Core 3: {why}; CapUnlocker missing, running on 3 cores");
            false
        }
        Err(e) => {
            crate::warn!("Core 3: probe thread not created ({e}); running on 3 cores");
            false
        }
    }
}
