//! Lines in the OBS log, and the guard that every callback runs under.
//!
//! OBS has no console, so its log is the only place where a user can find out why
//! something is missing. People share that log when they ask for help, so what
//! they listen to is only written when OBS was started with `--verbose`.

use std::ffi::{c_char, CString};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicU32, Ordering};

use crate::obs::{blog, LOG_DEBUG, LOG_INFO, LOG_WARNING};

pub(crate) fn warning(message: &str) {
    write(LOG_WARNING, message);
}

pub(crate) fn info(message: &str) {
    write(LOG_INFO, message);
}

/// For `--verbose` only.
pub(crate) fn debug(message: &str) {
    write(LOG_DEBUG, message);
}

fn write(level: i32, message: &str) {
    let message = format!("[lyra-obs] {message}").replace('\0', "");
    let text = CString::new(message).unwrap_or_default();
    // SAFETY: both strings end in a NUL, and libobs only reads them in the call.
    unsafe { blog(level, b"%s\0".as_ptr() as *const c_char, text.as_ptr()) };
}

/// Do the work of a callback, or return `failed` when it panics. libobs is C, and a
/// panic must not unwind into it.
pub(crate) fn guarded<T>(what: &str, failed: T, body: impl FnOnce() -> T) -> T {
    catch_unwind(AssertUnwindSafe(body)).unwrap_or_else(|panic| {
        // One that comes back in every frame must not fill the log.
        static TOLD: AtomicU32 = AtomicU32::new(0);
        if TOLD.fetch_add(1, Ordering::Relaxed) < 10 {
            let text = panic.downcast_ref::<String>().map(String::as_str);
            let text = text.or_else(|| panic.downcast_ref::<&str>().copied());
            warning(&format!("panic while {what}: {}", text.unwrap_or("?")));
        }
        failed
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::obs::base_set_log_handler;
    use std::ffi::{c_void, CStr};
    use std::sync::{Mutex, Once};

    static LINES: Mutex<Vec<(i32, String)>> = Mutex::new(Vec::new());

    unsafe extern "C" fn keep(
        level: i32,
        format: *const c_char,
        arguments: *const *const c_char,
        _: *mut c_void,
    ) {
        // A single string is what this crate writes; libobs has other lines too.
        if CStr::from_ptr(format).to_bytes() == b"%s" {
            let text = CStr::from_ptr(*arguments).to_string_lossy().into_owned();
            LINES.lock().unwrap().push((level, text));
        }
    }

    /// Keep what goes to the OBS log from here on.
    pub(crate) fn listen() {
        static LISTENING: Once = Once::new();
        // SAFETY: the handler has the type libobs calls, and lives as long.
        LISTENING.call_once(|| unsafe { base_set_log_handler(keep, std::ptr::null_mut()) });
    }

    /// The lines with `text` in them and their levels. All tests of the process write
    /// to the same log, so ask for something only yours can have said.
    pub(crate) fn written(text: &str) -> Vec<(i32, String)> {
        let lines = LINES.lock().unwrap();
        let wanted = lines.iter().filter(|(_, line)| line.contains(text));
        wanted.cloned().collect()
    }

    #[test]
    fn a_line_has_its_level_and_says_who_wrote_it() {
        listen();
        for (write, level) in [
            (warning as fn(&str), LOG_WARNING),
            (info, LOG_INFO),
            (debug, LOG_DEBUG),
        ] {
            let text = format!("100 %s of\0 level {level}");
            write(&text);
            let line = format!("[lyra-obs] 100 %s of level {level}");
            assert_eq!(written(&line), [(level, line)]);
        }
    }

    #[test]
    fn a_panic_ends_in_the_guard() {
        listen();
        assert_eq!(guarded("testing", 1, || 2), 2);
        assert_eq!(guarded("testing", 1, || panic!("on purpose")), 1);
        assert_eq!(guarded("testing", 1, || panic!("on purpose: {}", 3)), 1);
        assert_eq!(guarded("testing", 1, || std::panic::panic_any(3)), 1);
        let said = written("panic while testing: ");
        let said: Vec<_> = said
            .iter()
            .map(|(level, line)| (*level, line.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                (LOG_WARNING, "[lyra-obs] panic while testing: on purpose"),
                (LOG_WARNING, "[lyra-obs] panic while testing: on purpose: 3"),
                (LOG_WARNING, "[lyra-obs] panic while testing: ?"),
            ]
        );
        for _ in 0..30 {
            guarded("drawing thirty frames", (), || panic!("on purpose"));
        }
        let told = written("drawing thirty frames").len();
        assert!((1..=10).contains(&told), "{told} times");
    }

    /// Every function that libobs calls goes through [`guarded`], apart from the
    /// ones that only hand out a constant or keep a pointer.
    #[test]
    fn every_callback_catches_a_panic() {
        let trivial = [
            "source_name",
            "obs_module_set_pointer",
            "obs_module_ver",
            "obs_module_author",
            "obs_module_description",
        ];
        let sources = [include_str!("plugin.rs"), include_str!("spectrum.rs")];
        let mut count = 0;
        for source in sources {
            for callback in source.split("extern \"C\" fn ").skip(1) {
                let body = callback.split("\n}\n").next().unwrap();
                let name = body.split('(').next().unwrap();
                assert!(
                    trivial.contains(&name) || body.contains("guarded("),
                    "{name} lets a panic out"
                );
                count += 1;
            }
        }
        assert_eq!(count, 29);
    }
}
