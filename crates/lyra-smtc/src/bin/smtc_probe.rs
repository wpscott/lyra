//! SMTC probe: prints what the system reports and how the clock tracks it.
//!
//! ```text
//! smtc-probe                 watch for 6 seconds
//! smtc-probe --seconds 20    watch longer
//! ```
//!
//! Start a song in any player that publishes media controls (Spotify, Apple
//! Music, a browser tab, foobar2000) and run this. If nothing is playing it still
//! proves the session manager came up; it prints "no session".

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use lyra_clock::MediaClock;
use lyra_smtc::{age_us_from, filetime_now, Event};

fn main() {
    let seconds = std::env::args()
        .skip(1)
        .collect::<Vec<_>>()
        .windows(2)
        .find(|w| w[0] == "--seconds")
        .and_then(|w| w[1].parse::<u64>().ok())
        .unwrap_or(6);

    // Control mode: smtc-probe --solo kugou, --pause all, --seek 30000 qq
    let argv: Vec<String> = std::env::args().collect();
    if let Some(index) = argv.iter().position(|a| {
        a.starts_with("--solo")
            || a.starts_with("--play")
            || a.starts_with("--pause")
            || a.starts_with("--toggle")
            || a.starts_with("--next")
            || a.starts_with("--prev")
            || a.starts_with("--seek")
    }) {
        let verb = argv[index].trim_start_matches('-').to_string();
        let target = argv.get(index + 1).cloned().unwrap_or_default();
        let command = match verb.as_str() {
            "solo" => lyra_smtc::Command::Solo,
            "play" => lyra_smtc::Command::Play,
            "pause" => lyra_smtc::Command::Pause,
            "toggle" => lyra_smtc::Command::Toggle,
            "next" => lyra_smtc::Command::Next,
            "prev" => lyra_smtc::Command::Previous,
            "seek" => lyra_smtc::Command::Seek(target.parse().unwrap_or(0)),
            _ => unreachable!(),
        };
        let acted = lyra_smtc::command(if verb == "seek" { "" } else { &target }, command);
        if acted.is_empty() {
            println!("no session accepted the command");
        }
        for app in acted {
            println!("{verb} -> {app}");
        }
        return;
    }

    if std::env::args().any(|a| a == "--list") {
        let sessions = lyra_smtc::sessions();
        if sessions.is_empty() {
            println!("no sessions");
        }
        for session in sessions {
            println!(
                "app={:?} play={} pos={}ms len={:?} title={:?} artist={:?} album={:?} genres={:?}",
                session.app,
                session.playing,
                session.position_ms,
                session.duration_ms,
                session.title,
                session.artist,
                session.album,
                session.genres
            );
        }
        return;
    }

    println!("starting SMTC watcher for {seconds}s");

    let (mut watcher, rx) = match lyra_smtc::Watcher::start() {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("error: {err}");
            std::process::exit(1);
        }
    };

    let clock = MediaClock::new();
    let started = Instant::now();
    let deadline = started + Duration::from_secs(seconds);

    let mut positions = 0usize;
    let mut arts = 0usize;
    let mut sessions = 0usize;
    let mut saw_session = false;
    let mut last: Option<(i64, i64, bool)> = None;

    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        match rx.recv_timeout(remaining.min(Duration::from_millis(250))) {
            Ok(Event::Session(info)) => {
                sessions += 1;
                saw_session = true;
                println!(
                    "[{:>6.2}s] session  {:?} / {:?} / {:?}  len={}  app={}  art={}",
                    started.elapsed().as_secs_f32(),
                    info.title,
                    info.artist,
                    info.album,
                    info.duration_ms
                        .map(|d| format!("{:.1}s", d as f64 / 1000.0))
                        .unwrap_or_else(|| "-".into()),
                    if info.app.is_empty() { "-" } else { &info.app },
                    if info.has_art { "yes" } else { "no" }
                );
            }
            Ok(Event::Artwork { id, bytes }) => {
                arts += 1;
                println!(
                    "[{:>6.2}s] artwork  {}  {} bytes",
                    started.elapsed().as_secs_f32(),
                    id,
                    bytes.len()
                );
            }
            Ok(Event::Position {
                position_ms,
                updated_filetime,
                playing,
                rate,
            }) => {
                positions += 1;
                let age_us = age_us_from(updated_filetime, filetime_now());
                let observed = clock.observe_age(position_ms, age_us, playing, rate);
                let now = clock.position_ms();
                if let Some((p, at, _)) = last {
                    let drift = now - (p + (started.elapsed().as_millis() as i64 - at));
                    println!(
                        "[{:>6.2}s] position {:>8.3}s  age {:>4}ms  play={}  rate={rate:.3}  ->  clock {:>8.3}s  err {:>5}ms  drift {:>5}ms",
                        started.elapsed().as_secs_f32(),
                        position_ms as f64 / 1000.0,
                        age_us / 1000,
                        if playing { "y" } else { "n" },
                        now as f64 / 1000.0,
                        match observed {
                            lyra_clock::Observed::Adjusted { err_ms } => err_ms,
                            lyra_clock::Observed::Resynced { err_ms } => err_ms,
                            _ => 0,
                        },
                        drift
                    );
                } else {
                    println!(
                        "[{:>6.2}s] position {:>8.3}s  age {:>4}ms  play={}  rate={rate:.3}  ->  clock {:>8.3}s",
                        started.elapsed().as_secs_f32(),
                        position_ms as f64 / 1000.0,
                        age_us / 1000,
                        if playing { "y" } else { "n" },
                        now as f64 / 1000.0
                    );
                }
                last = Some((now, started.elapsed().as_millis() as i64, playing));
            }
            Ok(Event::Closed) => {
                println!("[{:>6.2}s] session closed", started.elapsed().as_secs_f32())
            }
            Ok(Event::Error(message)) => println!(
                "[{:>6.2}s] error: {message}",
                started.elapsed().as_secs_f32()
            ),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                println!("watcher thread exited");
                break;
            }
        }
    }

    watcher.stop();

    let snapshot = clock.snapshot();
    println!();
    println!(
        "sessions={sessions} positions={positions} artworks={arts} resyncs={} samples={}",
        snapshot.resyncs, snapshot.samples
    );
    if !saw_session {
        println!("no media session was active (start something and run again)");
    }
}
