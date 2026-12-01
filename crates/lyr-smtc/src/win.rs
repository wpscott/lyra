//! The Windows implementation.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use windows::Media::Control::GlobalSystemMediaTransportControlsSessionManager as SessionManager;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

use crate::model::{status_playing, timespan_ms, Event, MediaInfo, SmtcError};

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
            .name("lyr-smtc".into())
            .spawn(move || run(thread_stop, tx))
            .map_err(|err| SmtcError::Thread(err.to_string()))?;
        Ok((Watcher { stop, handle: Some(handle) }, rx))
    }

    /// Ask the thread to stop and wait for it.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }

    pub fn is_running(&self) -> bool {
        self.handle.as_ref().map(|h| !h.is_finished()).unwrap_or(false)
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
    let mut last_report: Option<Report> = None;
    let mut last_meta_poll: Option<Instant> = None;
    let mut open = false;

    while !stop.load(Ordering::SeqCst) {
        let session = manager.GetCurrentSession().ok().filter(|s| s.GetPlaybackInfo().is_ok());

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
                    album: props.AlbumTitle().map(|h| h.to_string()).unwrap_or_default(),
                    duration_ms: Some(end_ms - start_ms).filter(|d| *d > 0),
                    app: session.SourceAppUserModelId().map(|h| h.to_string()).unwrap_or_default(),
                    has_art: props.Thumbnail().is_ok(),
                };
                let changed = info != last_info;
                if changed {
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

#[derive(Debug, Clone, Copy, PartialEq)]
struct Report {
    position_ms: i64,
    updated_filetime: i64,
    playing: bool,
    rate_bits: u64,
}
