// Links vitaGL and the Sony stub libraries from the hard-float VitaSDK ($VITASDK).
fn main() {
    println!("cargo:rerun-if-env-changed=VITASDK");
    // When the program was built (UTC), for the log: which build a log came from.
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (days, rest) = ((secs / 86_400) as i64, secs % 86_400);
    // Days since 1970-01-01 to a civil date (Howard Hinnant's days_from_civil, inverted).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    println!("cargo:rustc-env=NVV_BUILD={y:04}-{m:02}-{d:02} {:02}:{:02} UTC", rest / 3600, rest % 3600 / 60);
    println!("cargo:rerun-if-changed=src");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("vita") {
        return; // host builds (cargo check/test on the PC) link nothing of the Vita
    }
    let sdk = std::env::var("VITASDK").expect("set VITASDK to the hard-float VitaSDK (see vita-env.sh)");
    println!("cargo:rustc-link-search=native={sdk}/arm-vita-eabi/lib");
    // A page of room after the code segment for vita-elf-create (see vita-gap.ld).
    let gap = std::path::Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("vita-gap.ld");
    println!("cargo:rerun-if-changed={}", gap.display());
    println!("cargo:rustc-link-arg=-Wl,-T,{}", gap.display());
    // Order matters for static archives: users first, their dependencies after.
    for lib in [
        "vitaGL",
        "vitashark",
        "SceShaccCgExt",
        "mathneon",
        "stdc++", // vitaGL's GLSL translator is C++
        "taihen_stub",
        "SceShaccCg_stub",
        "SceKernelDmacMgr_stub",
        "SceGxm_stub",
        "SceDisplay_stub",
        "SceCtrl_stub",
        "SceAudio_stub",
        "SceAvPlayer_stub",
        "SceTouch_stub",
        "SceMotion_stub",
        "SceAppMgr_stub",
        "SceAppUtil_stub",
        "SceNpTrophy_stub",
        "SceCommonDialog_stub",
        "SceSysmodule_stub",
        "SceIofilemgr_stub",
        "ScePower_stub",
        "SceKernelThreadMgr_stub",
        "SceSysmem_stub",
        "SceLibKernel_stub",
        "z",
        "m",
    ] {
        println!("cargo:rustc-link-lib=static={lib}");
    }
}
