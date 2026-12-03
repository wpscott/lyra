//! The Windows implementation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Media::Control::GlobalSystemMediaTransportControlsSession as Session;
use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as SessionManager;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

use crate::model::{
    filetime_now, status_playing, timespan_100ns, timespan_ms, Event, MediaInfo, SessionInfo,
    SessionTimeline, SmtcError,
};
use crate::timing::{Backoff, Timing};

/// How often the timeline and playback state are polled.
const POLL: Duration = Duration::from_millis(200);
/// How often the (comparatively expensive) metadata call is made while nothing
/// points to another song.
const META_REFRESH: Duration = Duration::from_millis(1000);
/// How long [`Watcher::stop`] waits for the thread.
const STOP_PATIENCE: Duration = Duration::from_secs(1);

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

    /// Ask the thread to stop and wait for it. Returns whether it has ended.
    ///
    /// The thread asks the players, and one that hangs does not answer. So the wait
    /// has an end, and the thread ends by itself when the player does. Until then a
    /// library with this code in it must stay loaded.
    pub fn stop(&mut self) -> bool {
        self.stop.store(true, Ordering::SeqCst);
        let Some(handle) = self.handle.take() else {
            return true;
        };
        handle.thread().unpark();
        let deadline = Instant::now() + STOP_PATIENCE;
        while !handle.is_finished() {
            if Instant::now() >= deadline {
                return false;
            }
            thread::sleep(Duration::from_millis(2));
        }
        let _ = handle.join();
        true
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
    let mut last_report: Option<Report> = None;
    let mut timing = Timing::default();
    let mut memory = MemoryTimeline::default();
    let mut last_meta_poll: Option<Instant> = None;
    // Until when every poll asks for the metadata.
    let mut eager_until: Option<Instant> = None;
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
            timing = Timing::default();
        }

        let Some(session) = session else {
            if open {
                open = false;
                last_info = MediaInfo::default();
                last_report = None;
                let _ = tx.send(Event::Closed);
            }
            thread::park_timeout(POLL);
            continue;
        };

        if !open {
            open = true;
            last_meta_poll = None;
        }

        let Ok(playback) = session.GetPlaybackInfo() else {
            thread::park_timeout(POLL);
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

        let published = SessionTimeline {
            position_ms,
            updated_filetime,
            start_ms,
            end_ms,
            playing,
            rate,
        };

        // Metadata first: a host that sees a position before it knows which track
        // it belongs to has to buffer it. A jump of the timeline may be another
        // song, whose title comes within moments. And where the wall clock counts
        // from the title, a late title is a late song.
        let now = Instant::now();
        if timing.jumps(&published, filetime_now()) {
            eager_until = Some(now + META_REFRESH);
        }
        let due = last_meta_poll.map_or(true, |at| now.duration_since(at) >= META_REFRESH)
            || eager_until.map_or(false, |until| now < until)
            || timing.estimates();
        let mut new_song = false;
        if due {
            last_meta_poll = Some(now);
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
                    // A length, an album or a cover that comes late is no other song.
                    new_song = (&info.title, &info.artist) != (&last_info.title, &last_info.artist);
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

        if new_song {
            memory.retry = Backoff::default();
        }
        let mut asked_memory = false;
        let read_memory = || {
            asked_memory = true;
            let read = memory.timeline(app_id_for_memory.as_deref())?;
            Some(read.position_ms)
        };
        let anchor = timing.observe(
            published,
            new_song,
            read_memory,
            filetime_now(),
            Instant::now(),
        );
        if !asked_memory {
            memory.reader = None;
        }

        let report = Report {
            position_ms: anchor.position_ms,
            updated_filetime: anchor.filetime,
            playing,
            rate_bits: rate.to_bits(),
        };
        if last_report != Some(report) {
            last_report = Some(report);
            let _ = tx.send(Event::Position {
                position_ms: anchor.position_ms,
                updated_filetime: anchor.filetime,
                playing,
                rate,
            });
        }

        // A stop wakes it up.
        thread::park_timeout(POLL);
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
    /// When to attach again after a failure. Attaching reads and scans a module of
    /// up to 39 MB, so a build that is not known must not cost that all the time.
    retry: Backoff,
}

impl MemoryTimeline {
    /// A plausible reading, or `None` to leave the caller on the wall clock.
    fn timeline(&mut self, app_id: Option<&str>) -> Option<lyra_players::Timeline> {
        let app_id = app_id?;
        let player = lyra_players::Player::from_app_id(app_id)?;
        if self.app.as_deref() != Some(app_id) {
            *self = MemoryTimeline {
                app: Some(app_id.to_string()),
                ..MemoryTimeline::default()
            };
        }

        if self.reader.is_none() && self.retry.is_due(Instant::now()) {
            match lyra_players::attach(player) {
                Ok(reader) => self.reader = Some(reader),
                Err(_) => self.retry.failed(Instant::now()),
            }
        }

        let reader = self.reader.as_mut()?;
        match lyra_players::read_validated(reader.as_mut()) {
            Ok(timeline) => {
                self.retry = Backoff::default();
                timeline.is_plausible().then_some(timeline)
            }
            Err(_) => {
                // The player may have restarted: let the next retry re-attach.
                self.reader = None;
                self.retry.failed(Instant::now());
                None
            }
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

/// A transport command aimed at one player.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Command {
    Play,
    Pause,
    Toggle,
    Next,
    Previous,
    /// To a position in milliseconds.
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
                .TryChangePlaybackPositionAsync(timespan_100ns(ms))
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
mod tests {
    use super::*;

    /// A watcher around a thread of the test. The real one would look at whatever
    /// plays on this machine.
    fn watcher(body: impl FnOnce(&AtomicBool) + Send + 'static) -> Watcher {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = thread::spawn(move || body(&thread_stop));
        Watcher {
            stop,
            handle: Some(handle),
        }
    }

    #[test]
    fn a_stop_wakes_the_thread_and_waits_for_it() {
        let mut watcher = watcher(|stop| {
            while !stop.load(Ordering::SeqCst) {
                thread::park_timeout(Duration::from_secs(60));
            }
        });
        assert!(watcher.is_running());
        assert!(watcher.stop());
        assert!(!watcher.is_running());
        assert!(watcher.stop(), "nothing is left to stop");
    }

    #[test]
    fn a_player_that_hangs_does_not_hold_the_host_up() {
        let (release, released) = mpsc::channel::<()>();
        let mut watcher = watcher(move |_| {
            let _ = released.recv();
        });
        let start = Instant::now();
        assert!(!watcher.stop(), "it cannot have ended");
        assert!(start.elapsed() < STOP_PATIENCE * 5);
        drop(release);
    }
}
