//! Loads the built `lyric_overlay.dll` and drives it exactly as a C host would.
//!
//! This is the only test that proves the exported symbol names, the calling
//! convention and the struct layout across the DLL boundary. It is skipped when
//! the DLL has not been built yet; run `cargo build -p lyr-abi` first.

#![cfg(windows)]

use std::ffi::c_void;
use std::path::{Path, PathBuf};

use windows::core::{HSTRING, PCSTR, PCWSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

#[repr(C)]
struct LyrOptions {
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
type Create = unsafe extern "C" fn(*const LyrOptions) -> *mut c_void;
type Destroy = unsafe extern "C" fn(*mut c_void);
type Start = unsafe extern "C" fn(*mut c_void) -> i32;
type Stop = unsafe extern "C" fn(*mut c_void) -> i32;
type IsRunning = unsafe extern "C" fn(*mut c_void) -> i32;
type SetLyrics = unsafe extern "C" fn(*mut c_void, *const u8, i32) -> i32;

const LYR_OK: i32 = 0;
const LYR_E_STATE: i32 = -2;
const EXPORTS: [&str; 15] = [
    "lyr_abi_version",
    "lyr_create",
    "lyr_destroy",
    "lyr_start",
    "lyr_stop",
    "lyr_is_running",
    "lyr_set_event_callback",
    "lyr_set_lyrics_text",
    "lyr_set_offset_ms",
    "lyr_last_error",
    "lyr_set_style",
    "lyr_reload_style",
    "lyr_style_json",
    "lyr_render_frame",
    "lyr_set_sprite",
];

fn dll_path() -> Option<PathBuf> {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target")
        .join(profile)
        .join("lyric_overlay.dll");
    path.exists().then_some(path)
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
    let Some(path) = dll_path() else {
        eprintln!("skipping: run `cargo build -p lyr-abi` to produce the dll");
        return;
    };

    let wide = HSTRING::from(path.to_string_lossy().as_ref());
    let module = unsafe { LoadLibraryW(PCWSTR(wide.as_ptr())) }.expect("LoadLibraryW failed");

    for name in EXPORTS {
        let _ = symbol(module, name);
    }

    unsafe {
        let version: AbiVersion = std::mem::transmute(symbol(module, "lyr_abi_version"));
        assert_eq!(version(), 1, "abi version");

        let create: Create = std::mem::transmute(symbol(module, "lyr_create"));
        let destroy: Destroy = std::mem::transmute(symbol(module, "lyr_destroy"));
        let start: Start = std::mem::transmute(symbol(module, "lyr_start"));
        let stop: Stop = std::mem::transmute(symbol(module, "lyr_stop"));
        let is_running: IsRunning = std::mem::transmute(symbol(module, "lyr_is_running"));
        let set_lyrics: SetLyrics = std::mem::transmute(symbol(module, "lyr_set_lyrics_text"));

        // Null options must be rejected without crashing the host.
        assert!(create(std::ptr::null()).is_null());

        let options = LyrOptions {
            struct_size: std::mem::size_of::<LyrOptions>() as u32,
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

        assert_eq!(start(engine), LYR_OK, "start");
        assert_eq!(is_running(engine), 1, "running after start");
        assert_eq!(start(engine), LYR_E_STATE, "double start");

        let lyrics = std::ffi::CString::new("[00:01.00]one\n[00:02.00]two\n").unwrap();
        assert_eq!(set_lyrics(engine, lyrics.as_ptr() as *const u8, 0), LYR_OK);

        assert_eq!(stop(engine), LYR_OK, "stop");
        assert_eq!(is_running(engine), 0, "stopped");
        destroy(engine);
    }
}
