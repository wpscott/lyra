//! Minimal host that drives `lyra_overlay.dll` through its C ABI.
//!
//! It links to nothing from this workspace on purpose: it resolves every symbol
//! at run time, exactly like a C, C# or C++ caller would, which is the point of
//! the exercise.
//!
//! ```text
//! cargo build -p lyra-abi
//! cargo run -p lyra-host -- --seconds 30
//! ```

use std::ffi::{c_char, c_void, CStr, CString};
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use windows::core::{HSTRING, PCSTR, PCWSTR};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

#[repr(C)]
struct LyraOptions {
    struct_size: u32,
    width: u32,
    height: u32,
    top_fraction: f32,
    flags: u32,
    font_path: *const c_char,
    cache_dir: *const c_char,
    library_dir: *const c_char,
    // Optional fields: zero and null mean "keep the default".
    font_family: *const c_char,
    font_px: f32,
    sung: u32,
    unsung: u32,
    idle: u32,
    font_style: u32,
    art_path: *const c_char,
    monitor: u32,
}

type EventFn = unsafe extern "C" fn(*mut c_void, i32, *const c_char);
type Create = unsafe extern "C" fn(*const LyraOptions) -> *mut c_void;
type Simple = unsafe extern "C" fn(*mut c_void) -> i32;
type SetCallback = unsafe extern "C" fn(*mut c_void, *mut c_void, Option<EventFn>) -> i32;
type LastError = extern "C" fn() -> *const c_char;
type SetLyrics = unsafe extern "C" fn(*mut c_void, *const c_char, i32) -> i32;
type RenderFrame = unsafe extern "C" fn(*mut c_void, u32, u32, i64, *mut u8, u32) -> i32;

const FLAG_FOLLOW: u32 = 1;
const FLAG_RESOLVE: u32 = 2;
const FLAG_WINDOW: u32 = 4;
const FLAG_OFFSCREEN: u32 = 16;

fn event_name(kind: i32) -> &'static str {
    match kind {
        1 => "READY",
        2 => "TRACK",
        3 => "LYRICS",
        4 => "LINE",
        5 => "CLOSED",
        6 => "ERROR",
        7 => "STOPPED",
        _ => "?",
    }
}

unsafe extern "C" fn on_event(_user: *mut c_void, kind: i32, json: *const c_char) {
    if json.is_null() {
        println!("[{}]", event_name(kind));
        return;
    }
    let text = CStr::from_ptr(json).to_string_lossy();
    println!("[{}] {}", event_name(kind), text);
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let seconds = args
        .iter()
        .position(|a| a == "--seconds")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(20);
    let offscreen = args.iter().any(|a| a == "--offscreen");
    let width = args
        .iter()
        .position(|a| a == "--width")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(1280);
    let height = args
        .iter()
        .position(|a| a == "--height")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(300);
    let save = args
        .iter()
        .position(|a| a == "--save")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let art = args
        .iter()
        .position(|a| a == "--art")
        .and_then(|i| args.get(i + 1))
        .map(|path| CString::new(path.as_str()).unwrap_or_default());
    let art_ptr = art.as_ref().map_or(std::ptr::null(), |path| path.as_ptr());

    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let dll = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join("target")
        .join(profile)
        .join("lyra_overlay.dll");
    if !dll.exists() {
        eprintln!(
            "error: {} not found, run `cargo build -p lyra-abi`",
            dll.display()
        );
        return ExitCode::from(1);
    }

    unsafe {
        let wide = HSTRING::from(dll.to_string_lossy().as_ref());
        let module = match LoadLibraryW(PCWSTR(wide.as_ptr())) {
            Ok(module) => module,
            Err(err) => {
                eprintln!("error: cannot load the dll: {err}");
                return ExitCode::from(1);
            }
        };

        let resolve = |name: &str| -> *const c_void {
            let text = std::ffi::CString::new(name).unwrap();
            match GetProcAddress(module, PCSTR(text.as_ptr() as *const u8)) {
                Some(function) => function as *const c_void,
                None => {
                    eprintln!("error: missing export {name}");
                    std::process::exit(1);
                }
            }
        };

        let create: Create = std::mem::transmute(resolve("lyra_create"));
        let destroy: unsafe extern "C" fn(*mut c_void) =
            std::mem::transmute(resolve("lyra_destroy"));
        let start: Simple = std::mem::transmute(resolve("lyra_start"));
        let stop: Simple = std::mem::transmute(resolve("lyra_stop"));
        let set_callback: SetCallback = std::mem::transmute(resolve("lyra_set_event_callback"));
        let last_error: LastError = std::mem::transmute(resolve("lyra_last_error"));

        let options = LyraOptions {
            struct_size: std::mem::size_of::<LyraOptions>() as u32,
            width,
            height,
            top_fraction: 0.55,
            flags: if offscreen {
                FLAG_FOLLOW | FLAG_RESOLVE | FLAG_OFFSCREEN
            } else {
                FLAG_FOLLOW | FLAG_RESOLVE | FLAG_WINDOW
            },
            font_path: std::ptr::null(),
            cache_dir: std::ptr::null(),
            library_dir: std::ptr::null(),
            font_family: std::ptr::null(),
            font_px: 0.0,
            sung: 0,
            unsung: 0,
            idle: 0,
            font_style: 0,
            art_path: art_ptr,
            monitor: 0,
        };

        let engine = create(&options);
        if engine.is_null() {
            let message = last_error();
            let text = if message.is_null() {
                String::new()
            } else {
                CStr::from_ptr(message).to_string_lossy().into_owned()
            };
            eprintln!("error: lyra_create failed: {text}");
            return ExitCode::from(1);
        }

        set_callback(engine, std::ptr::null_mut(), Some(on_event));
        if start(engine) != 0 {
            eprintln!("error: lyra_start failed");
            destroy(engine);
            return ExitCode::from(1);
        }

        if offscreen {
            // The whole point of the offscreen path: a foreign caller gets
            // pixels it can upload into its own scene.
            let set_lyrics: SetLyrics = std::mem::transmute(resolve("lyra_set_lyrics_text"));
            let render: RenderFrame = std::mem::transmute(resolve("lyra_render_frame"));
            let text = CString::new(
                "[00:00.00]Offscreen frame from a foreign caller\n[00:04.00]Second line\n",
            )
            .unwrap();
            if set_lyrics(engine, text.as_ptr(), 1) != 0 {
                eprintln!("error: lyra_set_lyrics_text failed");
            }
            let width = options.width;
            let height = options.height;
            let stride = width * 4;
            let mut buffer = vec![0u8; (stride * height) as usize];
            let mut frames = 0u32;
            let mut painted_frames = 0u32;
            let mut samples: Vec<Duration> = Vec::new();
            let deadline = Instant::now() + Duration::from_secs(seconds.min(10));
            let mut last_alpha = 0u64;
            while Instant::now() < deadline {
                let started = Instant::now();
                let code = render(engine, width, height, -1, buffer.as_mut_ptr(), stride);
                let elapsed = started.elapsed();
                if code == 0 {
                    frames += 1;
                    // The first few calls fault pages and warm the branch
                    // predictor; they are not what a steady-state caller sees.
                    if frames > 5 {
                        samples.push(elapsed);
                    }
                    let alpha: u64 = buffer.chunks_exact(4).map(|px| px[3] as u64).sum();
                    if alpha > 0 {
                        painted_frames += 1;
                        last_alpha = alpha;
                    }
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            if frames > 0 {
                samples.sort_unstable();
                let mean = samples.iter().sum::<Duration>() / samples.len().max(1) as u32;
                let p95 = samples
                    .get(samples.len() * 95 / 100)
                    .copied()
                    .unwrap_or_default();
                let worst = samples.last().copied().unwrap_or_default();
                println!(
                    "offscreen: {frames} frames, {painted_frames} painted, copy mean {:.3} ms, p95 {:.3} ms, worst {:.3} ms at {width}x{height}",
                    mean.as_secs_f64() * 1000.0,
                    p95.as_secs_f64() * 1000.0,
                    worst.as_secs_f64() * 1000.0,
                );
                println!("offscreen: summed alpha of the last painted frame {last_alpha}");
            } else {
                eprintln!("error: no frames were produced");
            }
            if let Some(path) = save {
                match std::fs::write(&path, &buffer) {
                    Ok(()) => println!("wrote {path} (BGRA, {stride} bytes per row)"),
                    Err(err) => eprintln!("error: cannot write {path}: {err}"),
                }
            }
            stop(engine);
            destroy(engine);
            println!("done");
            return ExitCode::SUCCESS;
        }

        println!("engine running for {seconds}s, press Esc in this console to stop early");
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while Instant::now() < deadline && !escape_pressed() {
            std::thread::sleep(Duration::from_millis(100));
        }

        stop(engine);
        destroy(engine);
        println!("done");
    }

    ExitCode::SUCCESS
}

/// Whether Esc was pressed in the console this program runs in.
///
/// The overlay never has the focus. Asking for the key whatever window has it would
/// take an Esc that is meant for a game or a browser.
fn escape_pressed() -> bool {
    extern "C" {
        fn _kbhit() -> i32;
        fn _getch() -> i32;
    }
    const ESC: i32 = 0x1B;

    while unsafe { _kbhit() } != 0 {
        match unsafe { _getch() } {
            ESC => return true,
            // The first of the two codes of an arrow or function key.
            0x00 | 0xE0 => {
                unsafe { _getch() };
            }
            _ => {}
        }
    }
    false
}
