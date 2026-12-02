//! The Windows implementation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Media::Control::GlobalSystemMediaTransportControlsSession as Session;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as SessionManager;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

use crate::model::{status_playing, timespan_ms, Event, MediaInfo, SessionInfo, SmtcError};

/// How often the timeline and playback state are polled.
const POLL: Duration = Duration::from_millis(200);
/// How often the (comparatively expensive) metadata call is made.
const META_REFRESH: Duration = Duration::from_millis(1000);

/// Owns the watcher thread. Dropping it stops the thread.
pub struct Watcher {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Watcher {
    /// Start watching the current media session.
    ///
    /// The returned receiver yields events until the watcher is stopped. The
    /// thread exits on its own if the session manager cannot be created, after
    /// sending one `Event::Error`.
    pub fn start() -> Result<(Watcher, Receiver<Event>), SmtcError> {
        let (tx, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::Builder::new()
            .name("lyra-smtc".into())
            .spawn(move || run(thread_stop, tx))
            .map_err(|err| SmtcError::Thread(err.to_string()))?;
        Ok((
            Watcher {
                stop,
                handle: Some(handle),
            },
            rx,
        ))
    }

    /// Ask the thread to stop and wait for it.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    pub fn is_running(&self) -> bool {
        self.handle
            .as_ref()
            .map(|h| !h.is_finished())
            .unwrap_or(false)
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Upper bound on the thumbnail size we are willing to read.
const MAX_ART_BYTES: u64 = 8 * 1024 * 1024;

/// Read the session thumbnail into memory. Returns `None` on any failure, which
/// is normal: many players publish no art at all.
fn read_thumbnail(
    props: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties,
) -> Option<Vec<u8>> {
    use windows::core::Interface;
    use windows::Storage::Streams::{DataReader, IRandomAccessStream};

    let reference = props.Thumbnail().ok()?;
    let with_type = reference.OpenReadAsync().ok()?.get().ok()?;
    let stream: IRandomAccessStream = with_type.cast().ok()?;

    let size = stream.Size().ok()?;
    if size == 0 || size > MAX_ART_BYTES {
        return None;
    }

    let input = stream.GetInputStreamAt(0).ok()?;
    let reader = DataReader::CreateDataReader(&input).ok()?;
    reader.LoadAsync(size as u32).ok()?.get().ok()?;

    let mut buffer = vec![0u8; size as usize];
    if reader.ReadBytes(&mut buffer).is_err() {
        return None;
    }
    let _ = reader.Close();
    let _ = stream.Close();
    Some(buffer)
}

fn run(stop: Arc<AtomicBool>, tx: Sender<Event>) {
    // A failed RoInitialize is not fatal: the apartment may already be set up by
    // the host process, and every COM call below reports its own error.
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    let manager = match SessionManager::RequestAsync().and_then(|op| op.get()) {
        Ok(manager) => manager,
        Err(err) => {
            let _ = tx.send(Event::Error(format!("{err}")));
            return;
        }
    };

    let mut last_info = MediaInfo::default();
    let mut last_session: Option<String> = None;
    // When a player reports no timeline, the position is derived from the wall
    // clock instead.
    let mut free_run = FreeRun::default();
    let mut last_report: Option<Report> = None;
    let mut memory = MemoryTimeline::default();
    let mut last_memory_error: Option<String> = None;
    let mut last_meta_poll: Option<Instant> = None;
    let mut open = false;

    while !stop.load(Ordering::SeqCst) {
        let session = pick_session(&manager);
        let session_id = session
            .as_ref()
            .and_then(|s| s.SourceAppUserModelId().ok())
            .map(|id| id.to_string());
        let app_id_for_memory = session_id.clone();
        if session_id != last_session {
            // A different player owns the screen: its timeline is unrelated to
            // the last one, so re-read both metadata and position at once.
            last_session = session_id;
            last_meta_poll = None;
            last_report = None;
            last_info = MediaInfo::default();
        }

        let Some(session) = session else {
            if open {
                open = false;
                last_info = MediaInfo::default();
                last_report = None;
                let _ = tx.send(Event::Closed);
            }
            thread::sleep(POLL);
            continue;
        };

        if !open {
            open = true;
            last_meta_poll = None;
        }

        let Ok(playback) = session.GetPlaybackInfo() else {
            thread::sleep(POLL);
            continue;
        };
        let status = playback.PlaybackStatus().map(|s| s.0).unwrap_or(0);
        let playing = status_playing(status).unwrap_or(false);
        let rate = playback
            .PlaybackRate()
            .ok()
            .and_then(|r| r.Value().ok())
            .filter(|r| r.is_finite() && *r > 0.0)
            .unwrap_or(1.0);

        let timeline = session.GetTimelineProperties().ok();
        let position_ms = timeline
            .as_ref()
            .and_then(|t| t.Position().ok())
            .map(|ts| timespan_ms(ts.Duration))
            .unwrap_or(0);
        let updated_filetime = timeline
            .as_ref()
            .and_then(|t| t.LastUpdatedTime().ok())
            .map(|dt| dt.UniversalTime)
            .unwrap_or(0);
        let end_ms = timeline
            .as_ref()
            .and_then(|t| t.EndTime().ok())
            .map(|ts| timespan_ms(ts.Duration))
            .unwrap_or(0);
        let start_ms = timeline
            .as_ref()
            .and_then(|t| t.StartTime().ok())
            .map(|ts| timespan_ms(ts.Duration))
            .unwrap_or(0);

        // Metadata first: a host that sees a position before it knows which track
        // it belongs to has to buffer it.
        let due = match last_meta_poll {
            None => true,
            Some(at) => at.elapsed() >= META_REFRESH,
        };
        if due {
            last_meta_poll = Some(Instant::now());
            if let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) {
                let info = MediaInfo {
                    title: props.Title().map(|h| h.to_string()).unwrap_or_default(),
                    artist: props.Artist().map(|h| h.to_string()).unwrap_or_default(),
                    album: props
                        .AlbumTitle()
                        .map(|h| h.to_string())
                        .unwrap_or_default(),
                    duration_ms: Some(end_ms - start_ms).filter(|d| *d > 0),
                    app: session
                        .SourceAppUserModelId()
                        .map(|h| h.to_string())
                        .unwrap_or_default(),
                    has_art: props.Thumbnail().is_ok(),
                };
                let changed = info != last_info;
                if changed {
                    // A new track restarts the free-running estimate.
                    free_run.reset();
                    last_info = info.clone();
                    let _ = tx.send(Event::Session(info.clone()));
                }

                // Fetch the art once per track: the stream read blocks this
                // thread for a few milliseconds, which a 1 Hz poll can absorb.
                if info.has_art && changed {
                    if let Some(bytes) = read_thumbnail(&props) {
                        let id = format!("{}|{}", info.title, info.artist);
                        let _ = tx.send(Event::Artwork { id, bytes });
                    }
                }
            }
        }

        // Sessions that never report a timeline (NetEase and KuGou among them)
        // claim to be playing while the position stays at zero. Without a
        // fallback the overlay would sit on the first line forever.
        let mut position_ms = position_ms;
        let mut updated_filetime = updated_filetime;
        if timeline_usable(start_ms, end_ms, position_ms) {
            free_run.forget();
            memory.reader = None;
        } else if let Some(read) =
            memory.timeline(app_id_for_memory.as_deref(), &mut last_memory_error)
        {
            // The player publishes no playhead, but its own memory has one.
            position_ms = read.position_ms;
            updated_filetime = crate::model::filetime_now();
        } else {
            position_ms = free_run.observe(playing, Instant::now());
            updated_filetime = crate::model::filetime_now();
        }

        let report = Report {
            position_ms,
            updated_filetime,
            playing,
            rate_bits: rate.to_bits(),
        };
        if last_report != Some(report) {
            last_report = Some(report);
            let _ = tx.send(Event::Position {
                position_ms,
                updated_filetime,
                playing,
                rate,
            });
        }

        thread::sleep(POLL);
    }
}

/// The session worth showing.
///
/// Several players publish at once. Windows nominates one as current, but it
/// picks by recent interaction rather than by playback, and it returns nothing
/// at all when every player is idle. Prefer whichever session is actually
/// playing, then the current one, then the first that answers.
fn pick_session(manager: &SessionManager) -> Option<Session> {
    // Debug aid: LYRA_SMTC_APP=cloudmusic pins the watcher to one player.
    let wanted = std::env::var("LYRA_SMTC_APP")
        .ok()
        .map(|a| a.to_lowercase());
    let current = manager.GetCurrentSession().ok();
    let current_id = current.as_ref().and_then(|s| s.SourceAppUserModelId().ok());

    let mut playing: Option<Session> = None;
    let mut any: Option<Session> = None;
    if let Ok(sessions) = manager.GetSessions() {
        for index in 0..sessions.Size().unwrap_or(0) {
            let Ok(session) = sessions.GetAt(index) else {
                continue;
            };
            let Ok(playback) = session.GetPlaybackInfo() else {
                continue;
            };
            let status = playback.PlaybackStatus().map(|s| s.0).unwrap_or(0);
            if status_playing(status).unwrap_or(false) {
                let is_current = match (&session.SourceAppUserModelId().ok(), &current_id) {
                    (Some(a), Some(b)) => a == b,
                    _ => false,
                };
                if playing.is_none() || is_current {
                    playing = Some(session.clone());
                }
            }
            if let Some(wanted) = &wanted {
                let app = session
                    .SourceAppUserModelId()
                    .map(|h| h.to_string().to_lowercase())
                    .unwrap_or_default();
                if app.contains(wanted.as_str()) {
                    return Some(session);
                }
            }
            if any.is_none() {
                any = Some(session);
            }
        }
    }

    playing
        .or_else(|| current.filter(|s| s.GetPlaybackInfo().is_ok()))
        .or(any)
}

/// A reader attached to one player's process.
///
/// Attaching costs a module scan, so it happens once per app and is dropped
/// when the player ends or a read fails.
#[derive(Default)]
struct MemoryTimeline {
    app: Option<String>,
    reader: Option<Box<dyn lyra_players::TimelineReader>>,
    /// When to try attaching again after a failure.
    retry_at: Option<Instant>,
}

/// How long to wait before re-attaching to a player that stopped answering.
const RETRY: Duration = Duration::from_secs(5);

/// A player this crate cannot read at all is not retried for long.
const UNSOLICITED: Duration = Duration::from_secs(3600);

impl MemoryTimeline {
    /// A plausible reading, or `None` to leave the caller on the wall clock.
    fn timeline(
        &mut self,
        app_id: Option<&str>,
        last_error: &mut Option<String>,
    ) -> Option<lyra_players::Timeline> {
        let app_id = app_id?;
        if self.app.as_deref() != Some(app_id) {
            let player = lyra_players::Player::from_app_id(app_id);
            *self = MemoryTimeline {
                app: Some(app_id.to_string()),
                reader: player.and_then(|p| lyra_players::attach(p).ok()),
                // A player this crate does not read never needs retrying.
                retry_at: if player.is_some() {
                    None
                } else {
                    Some(Instant::now() + UNSOLICITED)
                },
            };
        }

        // A dropped reader is retried on a slow cadence: attaching reads and
        // scans a module, which is far too much to do every poll.
        if self.reader.is_none() && self.retry_due() {
            if let Some(player) = lyra_players::Player::from_app_id(app_id) {
                match lyra_players::attach(player) {
                    Ok(reader) => {
                        self.reader = Some(reader);
                        self.retry_at = None;
                    }
                    Err(message) => {
                        if last_error.as_deref() != Some(message.as_str()) {
                            *last_error = Some(message);
                        }
                        self.retry_at = Some(Instant::now() + RETRY);
                    }
                }
            }
        }

        let reader = self.reader.as_mut()?;
        match lyra_players::read_validated(reader.as_mut()) {
            Ok(timeline) if timeline.is_plausible() => Some(timeline),
            Ok(_) => None,
            Err(message) => {
                if last_error.as_deref() != Some(message.as_str()) {
                    *last_error = Some(message);
                }
                // The player may have restarted: let the next retry re-attach.
                self.reader = None;
                self.retry_at = Some(Instant::now() + RETRY);
                None
            }
        }
    }

    fn retry_due(&self) -> bool {
        self.retry_at.map(|at| Instant::now() >= at).unwrap_or(true)
    }
}

/// Position for a session that never reports one.
///
/// The wall clock stands in, but a pause must not rewind it: the base
/// position is carried across a stop and only reset when the track changes.
#[derive(Debug, Default)]
struct FreeRun {
    /// Position the current run started from.
    base_ms: i64,
    /// When the run started; `None` while paused or before the first tick.
    started: Option<Instant>,
}

impl FreeRun {
    /// Forget everything: a new track starts at zero.
    fn reset(&mut self) {
        self.base_ms = 0;
        self.started = None;
    }

    /// Give up on the estimate: the player reports a real timeline.
    fn forget(&mut self) {
        self.started = None;
    }

    /// The position now, advancing only while playing.
    fn observe(&mut self, playing: bool, now: Instant) -> i64 {
        match (playing, self.started) {
            (true, Some(started)) => self.base_ms + now.duration_since(started).as_millis() as i64,
            (true, None) => {
                self.started = Some(now);
                self.base_ms
            }
            (false, Some(started)) => {
                // Freeze where it stood, so resuming continues from there.
                self.base_ms += now.duration_since(started).as_millis() as i64;
                self.started = None;
                self.base_ms
            }
            (false, None) => self.base_ms,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Report {
    position_ms: i64,
    updated_filetime: i64,
    playing: bool,
    rate_bits: u64,
}

/// Every session the system knows about, in the order it reports them.
pub fn sessions() -> Vec<SessionInfo> {
    let mut out = Vec::new();
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let Ok(manager) = SessionManager::RequestAsync().and_then(|op| op.get()) else {
        return out;
    };
    let Ok(sessions) = manager.GetSessions() else {
        return out;
    };
    for index in 0..sessions.Size().unwrap_or(0) {
        let Ok(session) = sessions.GetAt(index) else {
            continue;
        };
        let mut info = SessionInfo {
            app: session
                .SourceAppUserModelId()
                .map(|h| h.to_string())
                .unwrap_or_default(),
            ..Default::default()
        };
        if let Ok(playback) = session.GetPlaybackInfo() {
            let status = playback.PlaybackStatus().map(|s| s.0).unwrap_or(0);
            info.playing = status_playing(status).unwrap_or(false);
        }
        if let Ok(timeline) = session.GetTimelineProperties() {
            info.position_ms = timeline
                .Position()
                .map(|ts| timespan_ms(ts.Duration))
                .unwrap_or(0);
            let start = timeline
                .StartTime()
                .map(|ts| timespan_ms(ts.Duration))
                .unwrap_or(0);
            let end = timeline
                .EndTime()
                .map(|ts| timespan_ms(ts.Duration))
                .unwrap_or(0);
            info.duration_ms = Some(end - start).filter(|d| *d > 0);
        }
        if let Ok(props) = session.TryGetMediaPropertiesAsync().and_then(|op| op.get()) {
            info.title = props.Title().map(|h| h.to_string()).unwrap_or_default();
            info.artist = props.Artist().map(|h| h.to_string()).unwrap_or_default();
            info.album = props
                .AlbumTitle()
                .map(|h| h.to_string())
                .unwrap_or_default();
            if let Ok(genres) = props.Genres() {
                for index in 0..genres.Size().unwrap_or(0) {
                    if let Ok(value) = genres.GetAt(index) {
                        info.genres.push(value.to_string());
                    }
                }
            }
        }
        out.push(info);
    }
    out
}

/// Whether a session's own timeline can be trusted.
///
/// A session with no end time and a position of zero publishes nothing useful,
/// which is what the NetEase and KuGou clients do while claiming to play.
fn timeline_usable(start_ms: i64, end_ms: i64, position_ms: i64) -> bool {
    end_ms > start_ms && position_ms > 0
}

#[cfg(test)]
mod tests {
    use super::timeline_usable;

    #[test]
    fn a_real_timeline_is_usable() {
        assert!(timeline_usable(0, 260_480, 13_640));
    }

    #[test]
    fn a_session_without_a_timeline_is_not() {
        assert!(!timeline_usable(0, 0, 0));
        assert!(!timeline_usable(0, 0, 5_000));
    }
}

/// A transport command aimed at one player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    Seek(i64),
    /// Pause every other session, then play the target.
    Solo,
}

/// Send `command` to the sessions whose app id contains `target`.
///
/// Returns the app ids that accepted it. With `target` empty every session is
/// addressed, which is what the solo path uses to silence the others.
pub fn command(target: &str, command: Command) -> Vec<String> {
    let mut acted = Vec::new();
    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }
    let Ok(manager) = SessionManager::RequestAsync().and_then(|op| op.get()) else {
        return acted;
    };
    let Ok(sessions) = manager.GetSessions() else {
        return acted;
    };
    let wanted = target.to_lowercase();

    let matches = |session: &Session| -> bool {
        if wanted.is_empty() {
            return true;
        }
        session
            .SourceAppUserModelId()
            .map(|h| h.to_string().to_lowercase().contains(&wanted))
            .unwrap_or(false)
    };

    for index in 0..sessions.Size().unwrap_or(0) {
        let Ok(session) = sessions.GetAt(index) else {
            continue;
        };
        let app = session
            .SourceAppUserModelId()
            .map(|h| h.to_string())
            .unwrap_or_default();

        if command == Command::Solo {
            // Every session but the target is paused; the target is played.
            let ok = if matches(&session) {
                session
                    .TryPlayAsync()
                    .and_then(|op| op.get())
                    .unwrap_or(false)
            } else {
                session
                    .TryPauseAsync()
                    .and_then(|op| op.get())
                    .unwrap_or(false)
            };
            if ok {
                acted.push(app);
            }
            continue;
        }

        if !matches(&session) {
            continue;
        }
        let ok = match command {
            Command::Play => session
                .TryPlayAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
            Command::Pause => session
                .TryPauseAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
            Command::Toggle => session
                .TryTogglePlayPauseAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
            Command::Next => session
                .TrySkipNextAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
            Command::Previous => session
                .TrySkipPreviousAsync()
                .and_then(|op| op.get())
                .unwrap_or(false),
            Command::Seek(ms) => session
                .TryChangePlaybackPositionAsync(ms)
                .and_then(|op| op.get())
                .unwrap_or(false),
            Command::Solo => unreachable!(),
        };
        if ok {
            acted.push(app);
        }
    }
    acted
}

#[cfg(test)]
mod free_run_tests {
    use super::FreeRun;
    use std::time::{Duration, Instant};

    #[test]
    fn a_run_from_zero_advances_with_the_clock() {
        let start = Instant::now();
        let mut run = FreeRun::default();
        assert_eq!(run.observe(true, start), 0);
        assert_eq!(run.observe(true, start + Duration::from_secs(3)), 3_000);
    }

    #[test]
    fn a_pause_freezes_the_position_and_resuming_continues() {
        let start = Instant::now();
        let mut run = FreeRun::default();
        run.observe(true, start);
        assert_eq!(run.observe(false, start + Duration::from_secs(5)), 5_000);
        // Paused time does not count.
        assert_eq!(run.observe(false, start + Duration::from_secs(30)), 5_000);
        assert_eq!(run.observe(true, start + Duration::from_secs(30)), 5_000);
        assert_eq!(run.observe(true, start + Duration::from_secs(32)), 7_000);
    }

    #[test]
    fn a_new_track_starts_at_zero() {
        let start = Instant::now();
        let mut run = FreeRun::default();
        run.observe(true, start);
        run.observe(true, start + Duration::from_secs(60));
        run.reset();
        assert_eq!(run.observe(true, start + Duration::from_secs(61)), 0);
    }
}
