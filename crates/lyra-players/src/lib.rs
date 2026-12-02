//! A playhead for players that never publish one.
//!
//! NetEase and KuGou put metadata on SMTC but leave the position at zero, so
//! the only exact source is the player's own memory. This crate reads it, read
//! only, and refuses to guess: a build it does not recognise, a pattern that
//! does not match exactly once, a value that fails its bounds, or two reads that
//! disagree all produce an error instead of a number.
//!
//! Ported from AF Media Bar (MIT) — `Sources/KuGou/KuGou.cs`,
//! `KuGouBuildProfile.cs` and `Sources/NetEase/NetEase.cs`, the last of which is
//! itself derived from Kxnrl's NetEase DiscordRPC.

#![cfg_attr(not(windows), allow(unused))]

#[cfg(windows)]
mod kugou;
mod limits;
#[cfg(windows)]
mod netease;
mod pattern;
#[cfg(windows)]
mod pe;
#[cfg(windows)]
mod process;

pub use limits::{Timeline, MAX_DURATION_MS};

/// Which player to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Player {
    NetEase,
    KuGou,
}

impl Player {
    /// The process name a session's app id points at, if this crate reads it.
    pub fn from_app_id(app_id: &str) -> Option<Player> {
        let lower = app_id.to_lowercase();
        if lower.contains("cloudmusic") {
            Some(Player::NetEase)
        } else if lower.contains("kugou") {
            Some(Player::KuGou)
        } else {
            None
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Player::NetEase => "netease",
            Player::KuGou => "kugou",
        }
    }
}

/// Something that can report a playhead for one player.
pub trait TimelineReader {
    /// Read once. The caller decides whether to trust it, so this is cheap.
    fn read(&mut self) -> Result<Timeline, String>;

    /// How the addresses were found, for diagnostics.
    fn describe(&self) -> String {
        String::new()
    }
}

/// Diagnostic: how many processes this binary can see, and which look like
/// players. Used to tell "the client is closed" from "the sandbox hides it".
#[cfg(windows)]
pub fn debug_visibility() -> (usize, Vec<String>) {
    let pids = process::enum_pids();
    let names: Vec<String> = pids
        .iter()
        .filter_map(|pid| process::exe_name(*pid))
        .filter(|path| {
            let name = process::file_stem(path);
            name.contains("music") || name.contains("kugou")
        })
        .collect();
    (pids.len(), names)
}

/// Read twice, a moment apart, and accept only a pair that agrees.
///
/// A read that straddles a seek or a track change shows up as a jump; the
/// reference implementation rejects exactly that, and so does this.
pub fn read_validated(reader: &mut dyn TimelineReader) -> Result<Timeline, String> {
    let first = reader.read()?;
    std::thread::sleep(std::time::Duration::from_millis(30));
    let second = reader.read()?;
    if !limits::agree(&first, &second) {
        return Err("two readings disagreed".to_string());
    }
    Ok(second)
}
/// Attach to a player's process and return a reader for its timeline.
pub fn attach(player: Player) -> Result<Box<dyn TimelineReader>, String> {
    #[cfg(windows)]
    {
        match player {
            Player::NetEase => Ok(Box::new(netease::Reader::attach()?)),
            Player::KuGou => Ok(Box::new(kugou::Reader::attach()?)),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = player;
        Err("reading another process is only implemented on Windows".to_string())
    }
}

#[cfg(feature = "probe-ffi")]
/// The description of the last attached reader.
static LAST_DESCRIPTION: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

#[cfg(feature = "probe-ffi")]
/// The message from the last failed read, shared by the two entry points.
static LAST_ERROR: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());

/// C ABI so the readers can be exercised from a host that already has the
/// process access this crate needs. Returns 0 on success; the error text stays
/// available through [`lyra_players_error`].
///
/// `player` is 0 for NetEase and 1 for KuGou.
#[cfg(feature = "probe-ffi")]
#[no_mangle]
pub extern "C" fn lyra_players_read(
    player: u32,
    position_ms: *mut i64,
    duration_ms: *mut i64,
    playing: *mut i32,
) -> i32 {
    let which = match player {
        0 => Player::NetEase,
        1 => Player::KuGou,
        _ => {
            *LAST_ERROR.lock().unwrap() = "unknown player".to_string();
            return -1;
        }
    };
    let attached = attach(which).map(|reader| {
        *LAST_DESCRIPTION.lock().unwrap() = reader.describe();
        reader
    });
    match attached.and_then(|mut reader| reader.read()) {
        Ok(timeline) => {
            unsafe {
                if !position_ms.is_null() {
                    *position_ms = timeline.position_ms;
                }
                if !duration_ms.is_null() {
                    *duration_ms = timeline.duration_ms.unwrap_or(-1);
                }
                if !playing.is_null() {
                    *playing = i32::from(timeline.playing);
                }
            }
            0
        }
        Err(message) => {
            *LAST_ERROR.lock().unwrap() = message;
            -1
        }
    }
}

/// The message from the last failed [`lyra_players_read`].
#[cfg(feature = "probe-ffi")]
#[no_mangle]
pub extern "C" fn lyra_players_error(buffer: *mut u8, size: usize) -> usize {
    let text = LAST_ERROR.lock().map(|s| s.clone()).unwrap_or_default();
    let bytes = text.as_bytes();
    let count = bytes.len().min(size.saturating_sub(1));
    unsafe {
        if !buffer.is_null() && size > 0 {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, count);
            *buffer.add(count) = 0;
        }
    }
    count
}
/// Describe how the last attached reader found its addresses.
#[cfg(feature = "probe-ffi")]
#[no_mangle]
pub extern "C" fn lyra_players_describe(buffer: *mut u8, size: usize) -> usize {
    let text = LAST_DESCRIPTION
        .lock()
        .map(|s| s.clone())
        .unwrap_or_default();
    let bytes = text.as_bytes();
    let count = bytes.len().min(size.saturating_sub(1));
    unsafe {
        if !buffer.is_null() && size > 0 {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), buffer, count);
            *buffer.add(count) = 0;
        }
    }
    count
}
