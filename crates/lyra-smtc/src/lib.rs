//! System media transport controls watcher.
//!
//! Windows exposes every media session through `Windows.Media.Control`: the
//! session manager reports which app is playing, its metadata, and a timeline
//! whose position is only valid at the instant the player last updated it. That
//! last part is the whole reason this crate exists in its current shape: the
//! watcher forwards `(position, updated_filetime, playing, rate)` and lets the
//! clock work out how stale the report is when it is applied. Players differ in
//! when they update, so [`model::Playhead`] first makes sure that the time since
//! the stamp is time the track was playing. For the ones that publish no position,
//! the playhead in the player's memory or the wall clock stands in.
//!
//! The session manager is a consumer API and works from an unpackaged desktop
//! process. Only *publishing* media controls requires package identity, which is
//! why tools that drive SMTC from a normal `.exe` work at all.
//!
//! Threading: one worker initialises the apartment as MTA, blocks on
//! `RequestAsync().get()` once, then polls. Polling rather than subscribing to
//! per-session events keeps the code small and works around players that do not
//! raise timeline events reliably; five reads per second of a handful of
//! properties is not measurable.

#![cfg_attr(not(windows), allow(unused))]

pub mod model;

mod timing;

#[cfg(windows)]
mod win;

pub use model::{age_us_from, filetime_now, Event, MediaInfo, SessionInfo, SmtcError, COVER_WAIT};

#[cfg(windows)]
pub use win::{command, sessions, Command, Watcher};

#[cfg(not(windows))]
pub use unsupported::Watcher;

#[cfg(not(windows))]
mod unsupported {
    use crate::model::{Event, SmtcError};
    use std::sync::mpsc::Receiver;

    /// Stub used on non-Windows targets so the workspace still builds.
    pub struct Watcher;

    impl Watcher {
        pub fn start() -> Result<(Watcher, Receiver<Event>), SmtcError> {
            Err(SmtcError::Unsupported)
        }

        pub fn stop(&mut self) -> bool {
            true
        }
    }
}
