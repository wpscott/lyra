//! Loads the built `lyra_overlay.dll` and drives it exactly as a C host would.
//!
//! This is the only test that proves the exported symbol names, the calling
//! convention and the struct layout across the DLL boundary.

#![cfg(windows)]

use std::ffi::c_void;
use std::path::PathBuf;

use windows::core::{HSTRING, PCSTR, PCWSTR};
use windows::Win32::Foundation::FreeLibrary;
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress, LoadLibraryW};

#[repr(C)]
struct LyraOptions {
    struct_size: u32,
    width: u32,
    height: u32,
    top_fraction: f32,
    flags: u32,
    font_path: *const u8,
    cache_dir: *const u8,
    library_dir: *const u8,
}

type AbiVersion = extern "C" fn() -> u32;
type Create = unsafe extern "C" fn(*const LyraOptions) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Start = unsafe extern "C" fn(*mut c_void) -> i32;
type Stop = unsafe extern "C" fn(*mut c_void) -> i32;
type IsRunning = unsafe extern "C" fn(*mut c_void) -> i32;
type SetLyrics = unsafe extern "C" fn(*mut c_void, *const u8, i32) -> i32;

const LYRA_OK: i32 = 0;
const LYRA_E_STATE: i32 = -2;
const EXPORTS: [&str; 15] = [
    "lyra_abi_version",
    "lyra_create",
    "lyra_destroy",
    "lyra_start",
    "lyra_stop",
    "lyra_is_running",
    "lyra_set_event_callback",
    "lyra_set_lyrics_text",
    "lyra_set_offset_ms",
    "lyra_last_error",
    "lyra_set_style",
    "lyra_reload_style",
    "lyra_style_json",
    "lyra_render_frame",
    "lyra_set_sprite",
];

/// Finds the DLL Cargo built for this profile. Cargo places it either beside
/// the integration test (`deps/`) or in a sibling `build/lyra-abi/<hash>/out`
/// folder; this checks both.
fn dll_path() -> PathBuf {
    let exe = std::env::current_exe().unwrap();
    let beside = exe.with_file_name("lyra_overlay.dll");
    if beside.is_file() {
        return beside;
    }
    let package_build = exe.parent().unwrap().parent().unwrap().parent().unwrap();
    std::fs::read_dir(package_build)
        .unwrap_or_else(|e| panic!("cannot read {}: {e}", package_build.display()))
        .filter_map(|entry| {
            let path = entry.ok()?.path().join("out").join("lyra_overlay.dll");
            let changed = path.metadata().ok()?.modified().ok()?;
            Some((changed, path))
        })
        .max_by_key(|(changed, _)| *changed)
        .map(|(_, path)| path)
        .unwrap_or_else(|| {
            panic!(
                "lyra_overlay.dll was not built under {}",
                package_build.display()
            )
        })
}

fn symbol(module: windows::Win32::Foundation::HMODULE, name: &str) -> *const c_void {
    let c_name = std::ffi::CString::new(name).unwrap();
    unsafe {
        match GetProcAddress(module, PCSTR(c_name.as_ptr() as *const u8)) {
            Some(function) => function as *const c_void,
            None => panic!("export {name} is missing"),
        }
    }
}

#[test]
fn exports_resolve_and_the_engine_runs() {
    let wide = HSTRING::from(dll_path().as_os_str());
    let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.expect("LoadLibraryW failed");

    for name in EXPORTS {
        let _ = symbol(module, name);
    }

    unsafe {
        let version: AbiVersion = std::mem::transmute(symbol(module, "lyra_abi_version"));
        assert_eq!(version(), 1, "abi version");

        let create: Create = std::mem::transmute(symbol(module, "lyra_create"));
        let destroy: Destroy = std::mem::transmute(symbol(module, "lyra_destroy"));
        let start: Start = std::mem::transmute(symbol(module, "lyra_start"));
        let stop: Stop = std::mem::transmute(symbol(module, "lyra_stop"));
        let is_running: IsRunning = std::mem::transmute(symbol(module, "lyra_is_running"));
        let set_lyrics: SetLyrics = std::mem::transmute(symbol(module, "lyra_set_lyrics_text"));

        // Null options must be rejected without crashing the host.
        assert!(create(std::ptr::null()).is_null());

        let options = LyraOptions {
            struct_size: std::mem::size_of::<LyraOptions>() as u32,
            width: 640,
            height: 200,
            top_fraction: 0.5,
            flags: 2, // resolve only: headless, no session, no window
            font_path: std::ptr::null(),
            cache_dir: std::ptr::null(),
            library_dir: std::ptr::null(),
        };
        let engine = create(&options);
        assert!(!engine.is_null(), "create failed");

        assert_eq!(start(engine), LYRA_OK, "start");
        assert_eq!(is_running(engine), 1, "running after start");
        assert_eq!(start(engine), LYRA_E_STATE, "double start");

        let lyrics = std::ffi::CString::new("[00:01.00]one\n[00:02.00]two\n").unwrap();
        assert_eq!(set_lyrics(engine, lyrics.as_ptr() as *const u8, 0), LYRA_OK);

        assert_eq!(stop(engine), LYRA_OK, "stop");
        assert_eq!(is_running(engine), 0, "stopped");
        destroy(engine);

        // A host may unload the library now. No thread is left in it, and nothing
        // else holds on to it.
        FreeLibrary(module).expect("FreeLibrary failed");
        let loaded = GetModuleHandleW(PCWSTR(wide.as_ptr()));
        assert!(loaded.is_err(), "the library is still loaded");
    }
}
