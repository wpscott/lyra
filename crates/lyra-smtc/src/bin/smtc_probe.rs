//! SMTC probe: prints what the system reports and how the clock tracks it.
//!
//! ```text
//! smtc-probe                 watch for 6 seconds
//! smtc-probe --seconds 20    watch longer
//! smtc-probe --list          every session there is
//! smtc-probe --solo kugou    play this one and pause the others
//! smtc-probe --seek 30000 qq go to 30 seconds in this one
//! ```
//!
//! `--play`, `--pause`, `--toggle`, `--next` and `--prev` work like `--solo`. The
//! name is any part of the player's app id, and `all` means every player.
//!
//! Start a song in any player that publishes media controls (Spotify, Apple
//! Music, a browser tab, foobar2000) and run this. If nothing is playing it still
//! proves the session manager came up; it prints "no session".

use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

use lyra_clock::MediaClock;
use lyra_smtc::{age_us_from, filetime_now, Event};

const USAGE: &str = "\
usage: smtc-probe [--seconds N]     watch what the system reports
       smtc-probe --list            every session there is
       smtc-probe --solo PLAYER     play this one and pause the others
       smtc-probe --play|--pause|--toggle|--next|--prev PLAYER
       smtc-probe --seek MS PLAYER

PLAYER is any part of the player's app id, or all";

/// The command the arguments ask for and the player it is for, if they ask for one.
fn control(args: &[String]) -> Option<Result<(lyra_smtc::Command, String), String>> {
    use lyra_smtc::Command;
    let verbs = [
        ("--solo", Command::Solo),
        ("--play", Command::Play),
        ("--pause", Command::Pause),
        ("--toggle", Command::Toggle),
        ("--next", Command::Next),
        ("--prev", Command::Previous),
        ("--seek", Command::Seek(0)),
    ];
    let (index, mut command) = args.iter().enumerate().find_map(|(index, arg)| {
        let (_, command) = verbs.iter().find(|(verb, _)| verb == arg)?;
        Some((index, *command))
    })?;
    let mut rest = args[index + 1..].iter();
    if let Command::Seek(position_ms) = &mut command {
        match rest.next().map(|ms| ms.parse()) {
            Some(Ok(ms)) => *position_ms = ms,
            _ => return Some(Err("--seek takes milliseconds and a player".into())),
        }
    }
    Some(match rest.next().map(String::as_str) {
        None => Err(format!("{} needs a player, or all", args[index])),
        Some("all") => Ok((command, String::new())),
        Some(player) => Ok((command, player.to_string())),
    })
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!("{USAGE}");
        return;
    }
    let seconds = argv
        .windows(2)
        .find(|w| w[0] == "--seconds")
        .and_then(|w| w[1].parse::<u64>().ok())
        .unwrap_or(6);

    if let Some(control) = control(&argv) {
        let (command, player) = control.unwrap_or_else(|message| {
            eprintln!("{message}");
            std::process::exit(2);
        });
        let acted = lyra_smtc::command(&player, command);
        if acted.is_empty() {
            println!("no session accepted the command");
        }
        for app in acted {
            println!("{command:?} -> {app}");
        }
        return;
    }

    if argv.iter().any(|arg| arg == "--list") {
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

#[cfg(test)]
mod tests {
    use super::control;
    use lyra_smtc::Command;

    #[test]
    fn a_command_goes_to_the_player_it_names() {
        let asked = |line: &str| {
            let args: Vec<String> = line.split_whitespace().map(String::from).collect();
            control(&args)
        };
        let to = |command, player: &str| Some(Ok((command, player.to_string())));
        assert_eq!(asked("--solo kugou"), to(Command::Solo, "kugou"));
        assert_eq!(asked("--pause all"), to(Command::Pause, ""));
        assert_eq!(asked("--seek 30000 qq"), to(Command::Seek(30_000), "qq"));
        assert_eq!(asked("--seconds 20"), None);
        assert_eq!(asked("--list"), None);
        // Nothing is done to every player because a name is missing.
        for incomplete in ["--pause", "--seek", "--seek 30000", "--seek qq"] {
            assert!(matches!(asked(incomplete), Some(Err(_))), "{incomplete}");
        }
    }
}
