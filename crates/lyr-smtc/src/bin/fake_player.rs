//! Plays a local file with muted audio so the system has a real media session.
//!
//! Used to exercise the SMTC watcher without depending on Spotify or a browser
//! tab. `MediaPlayer` publishes to the system transport controls on its own once
//! it is playing, which makes this the cheapest way to produce a deterministic
//! session for tests.
//!
//! ```text
//! fake-player <file> [--seconds 20]
//! ```

use std::time::Duration;

use windows::core::HSTRING;
use windows::Foundation::Uri;
use windows::Media::Core::MediaSource;
use windows::Media::MediaPlaybackType;
use windows::Media::Playback::MediaPlayer;
use windows::Win32::System::WinRT::{RoInitialize, RO_INIT_MULTITHREADED};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(path) = args.first() else {
        eprintln!("usage: fake-player <file> [--seconds N]");
        std::process::exit(2);
    };
    let seconds = flag(&args, "--seconds")
        .and_then(|v| v.parse().ok())
        .unwrap_or(20);
    let title = flag(&args, "--title").unwrap_or_else(|| "Test Fixture Track".to_string());
    let artist = flag(&args, "--artist").unwrap_or_else(|| "Fake Player".to_string());

    unsafe {
        let _ = RoInitialize(RO_INIT_MULTITHREADED);
    }

    if let Err(err) = play(path, seconds, &title, &artist) {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn flag(args: &[String], name: &str) -> Option<String> {
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1))
        .cloned()
}

fn play(path: &str, seconds: u64, title: &str, artist: &str) -> windows::core::Result<()> {
    let normalized = path.replace('\\', "/");
    let uri = Uri::CreateUri(&HSTRING::from(format!("file:///{normalized}")))?;
    let source = MediaSource::CreateFromUri(&uri)?;

    let player = MediaPlayer::new()?;
    player.SetIsMuted(true)?;
    player.SetSource(&source)?;

    // The command manager is what makes the system transport controls appear and
    // accept input; without it the session stays hidden on some builds.
    if let Ok(manager) = player.CommandManager() {
        let _ = manager.SetIsEnabled(true);
    }

    player.Play()?;
    println!("playing {path} for {seconds}s");

    // Give the source half a second to load, then publish metadata. The player
    // otherwise leaves title and artist empty for a bare file URI.
    std::thread::sleep(Duration::from_millis(500));
    set_metadata(&player, title, artist);

    let quantum = Duration::from_millis(250);
    let mut elapsed = Duration::from_millis(500);
    while elapsed < Duration::from_secs(seconds) {
        std::thread::sleep(quantum);
        elapsed += quantum;
    }

    player.Pause()?;
    Ok(())
}

/// Publish title/artist/album so the session looks like a real one.
fn set_metadata(player: &MediaPlayer, title: &str, artist: &str) {
    let Ok(controls) = player.SystemMediaTransportControls() else {
        eprintln!("note: system transport controls unavailable, metadata stays empty");
        return;
    };
    let _ = controls.SetIsEnabled(true);
    let Ok(updater) = controls.DisplayUpdater() else {
        return;
    };
    let _ = updater.SetType(MediaPlaybackType::Music);
    if let Ok(music) = updater.MusicProperties() {
        let _ = music.SetTitle(&HSTRING::from(title));
        let _ = music.SetArtist(&HSTRING::from(artist));
        let _ = music.SetAlbumTitle(&HSTRING::from("Lyric Overlay Harness"));
    }
    let _ = updater.Update();
    println!("metadata published");
}
