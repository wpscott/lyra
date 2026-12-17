//! Command line preview for the lyric pipeline.
//!
//! ```text
//! lyra-cli <file>                 list every line with its timing
//! lyra-cli <file> --at 12345      show the frame at 12.345 s
//! lyra-cli <file> --at 12345 --digest
//! lyra-cli <file> --play          drive the media clock in real time
//! lyra-cli <file> --follow        follow what is playing
//! ```
//!
//! `--offset` overrides any `[offset:]` tag, positive values shift lyrics
//! earlier, matching the LRC convention.

use std::io::Write;
use std::process::ExitCode;
use std::time::Duration;

use lyra_clock::MediaClock;
use lyra_model::{Cursor, Lyrics};
use lyra_parse::Format;
use lyra_scene::{ApproxMetrics, Builder, Scene, Theme, WritingMode};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;

struct Args {
    path: String,
    at: Option<i64>,
    offset: Option<i64>,
    digest: bool,
    play: bool,
    follow: bool,
    vertical: bool,
    seconds: Option<u64>,
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(Some(args)) => args,
        Ok(None) => return ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("error: {message}");
            eprintln!();
            usage();
            return ExitCode::from(2);
        }
    };

    let text = match std::fs::read_to_string(&args.path) {
        Ok(text) => text,
        Err(err) => {
            eprintln!("error: cannot read {}: {err}", args.path);
            return ExitCode::from(1);
        }
    };

    let format = lyra_parse::detect(&text);
    let parsed = match args.offset {
        Some(offset) => lyra_parse::parse_with_offset(&text, offset),
        None => lyra_parse::parse(&text),
    };
    let lyrics = match parsed {
        Ok(lyrics) => lyrics,
        Err(err) => {
            eprintln!("error: {} ({})", err, format.as_str());
            return ExitCode::from(1);
        }
    };

    print_header(&lyrics, format, &args.path);

    if args.follow {
        follow(&lyrics, args.digest, args.seconds, args.vertical);
    } else if args.play {
        play(&lyrics, args.digest, args.seconds, args.vertical);
    } else if let Some(at) = args.at {
        print_frame(&lyrics, at, args.digest, args.vertical);
    } else {
        print_document(&lyrics);
    }

    ExitCode::SUCCESS
}

fn parse_args() -> Result<Option<Args>, String> {
    let mut args = std::env::args().skip(1);
    let Some(path) = args.next() else {
        return Ok(None);
    };
    if path == "-h" || path == "--help" {
        return Ok(None);
    }
    let mut out = Args {
        path,
        at: None,
        offset: None,
        digest: false,
        play: false,
        follow: false,
        vertical: false,
        seconds: None,
    };
    let collected: Vec<String> = args.collect();
    let mut i = 0;
    while i < collected.len() {
        match collected[i].as_str() {
            "--at" => {
                let value = collected
                    .get(i + 1)
                    .ok_or("--at needs a millisecond value")?;
                out.at = Some(
                    value
                        .parse()
                        .map_err(|_| format!("bad --at value: {value}"))?,
                );
                i += 2;
            }
            "--offset" => {
                let value = collected
                    .get(i + 1)
                    .ok_or("--offset needs a millisecond value")?;
                out.offset = Some(
                    value
                        .parse()
                        .map_err(|_| format!("bad --offset value: {value}"))?,
                );
                i += 2;
            }
            "--seconds" => {
                let value = collected.get(i + 1).ok_or("--seconds needs a number")?;
                out.seconds = Some(
                    value
                        .parse()
                        .map_err(|_| format!("bad --seconds value: {value}"))?,
                );
                i += 2;
            }
            "--digest" => {
                out.digest = true;
                i += 1;
            }
            "--play" => {
                out.play = true;
                i += 1;
            }
            "--follow" => {
                out.follow = true;
                i += 1;
            }
            "--vertical" => {
                out.vertical = true;
                i += 1;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    Ok(Some(out))
}

fn usage() {
    println!(
        "usage: lyra-cli <lyrics-file> [--at MS] [--offset MS] [--digest] [--play] [--follow] [--vertical]"
    );
    println!();
    println!("  --at MS       render the frame at the given millisecond");
    println!("  --offset MS   override the file offset, positive shifts lyrics earlier");
    println!("  --digest      print the renderer-independent scene description");
    println!("  --play        drive the media clock in real time");
    println!("  --follow      drive the clock from the system media session (Windows)");
    println!("  --vertical    preview vertical CJK layout for eligible lyrics");
    println!("  --seconds N   stop playback or follow mode after N seconds");
}

fn print_header(lyrics: &Lyrics, format: Format, path: &str) {
    println!("file    {path}");
    println!("format  {}", format.as_str());
    println!("sync    {}", lyrics.sync.as_str());
    println!("lines   {}", lyrics.len());
    println!("length  {}", timecode(lyrics.total_duration_ms()));
    if let Some(title) = &lyrics.meta.title {
        println!("title   {title}");
    }
    if let Some(artist) = &lyrics.meta.artist {
        println!("artist  {artist}");
    }
    if lyrics.meta.offset_ms != 0 {
        println!("offset  {}", lyrics.meta.offset_ms);
    }
    let issues = lyrics.validate();
    if !issues.is_empty() {
        println!(
            "issues  {}",
            issues
                .iter()
                .map(|i| i.to_string())
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    println!();
}

fn print_document(lyrics: &Lyrics) {
    for (i, line) in lyrics.lines.iter().enumerate() {
        let syllables = if line.is_syllable_synced() {
            format!(" [{} syl]", line.syllables.len())
        } else {
            String::new()
        };
        println!(
            "{:>3}  {} - {}  {}{}",
            i,
            timecode(line.start_ms),
            timecode(line.end_ms),
            if line.text.is_empty() {
                "(gap)"
            } else {
                line.text.as_str()
            },
            syllables
        );
        if let Some(translation) = &line.translation {
            println!("      {}", translation);
        }
    }
}

fn print_frame(lyrics: &Lyrics, at_ms: i64, digest: bool, vertical: bool) {
    let mut cursor: Cursor = lyrics.cursor();
    let idx = cursor.active(&lyrics.lines, at_ms);
    println!("frame at {}", timecode(at_ms));
    match idx {
        None => println!("  no active line"),
        Some(i) => {
            let line = &lyrics.lines[i];
            let progress = line.progress_at(at_ms);
            println!("  line {}  {}", i, line.text);
            if let Some(translation) = &line.translation {
                println!("        {}", translation);
            }
            if let Some((syl_idx, frac)) = line.syllable_at(at_ms) {
                let syl = &line.syllables[syl_idx];
                println!(
                    "  syllable {} {:?} {:.0}% ({:.1}s of {:.1}s)",
                    syl_idx,
                    syl.text,
                    frac * 100.0,
                    frac * syl.dur_ms as f32 / 1000.0,
                    syl.dur_ms as f32 / 1000.0
                );
            }
            println!("  [{}] {:>3.0}%", bar(progress, 32), progress * 100.0);
        }
    }

    if digest {
        let scene = build_scene(lyrics, at_ms, vertical);
        println!();
        print!("{}", scene.digest());
    }
}

fn build_scene(lyrics: &Lyrics, at_ms: i64, vertical: bool) -> Scene {
    let theme = Theme {
        writing_mode: if vertical {
            WritingMode::Vertical
        } else {
            WritingMode::Horizontal
        },
        ..Theme::default()
    };
    let metrics = ApproxMetrics::default();
    let builder = Builder::new(lyrics, &theme, &metrics, WIDTH, HEIGHT);
    let mut cursor = lyrics.cursor();
    builder.build(at_ms, &mut cursor)
}

fn play(lyrics: &Lyrics, digest: bool, seconds: Option<u64>, vertical: bool) {
    let clock = MediaClock::new();
    clock.seek_to(0);
    clock.set_paused(false);

    let deadline = seconds.map(|s| std::time::Instant::now() + Duration::from_secs(s));
    let total = lyrics.total_duration_ms() + 1_000;
    let mut cursor = lyrics.cursor();
    let mut last: Option<usize> = None;
    let mut stdout = std::io::stdout();

    println!("playing, ctrl-c to stop");
    loop {
        if let Some(deadline) = deadline {
            if std::time::Instant::now() >= deadline {
                break;
            }
        }
        let t = clock.position_ms();
        if t > total {
            println!();
            println!("end of track");
            break;
        }
        let idx = cursor.active(&lyrics.lines, t);
        if idx != last {
            last = idx;
            match idx {
                Some(i) => {
                    let line = &lyrics.lines[i];
                    print!("\r\x1b[2K{} {}", timecode(line.start_ms), line.text);
                }
                None => print!("\r\x1b[2K{} (intro)", timecode(t)),
            }
            let _ = stdout.flush();
            if digest {
                println!();
                println!(
                    "{}",
                    build_scene(lyrics, t, vertical)
                        .digest()
                        .lines()
                        .next()
                        .unwrap_or("")
                );
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Follow the live system media session.
///
/// The lyric file is fixed on the command line for now; matching a file to the
/// playing track is the resolver's job and does not exist yet.
#[cfg(windows)]
fn follow(lyrics: &Lyrics, digest: bool, seconds: Option<u64>, vertical: bool) {
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Instant;

    use lyra_smtc::{age_us_from, filetime_now, Event, Watcher};

    let (mut watcher, events) = match Watcher::start() {
        Ok(pair) => pair,
        Err(err) => {
            eprintln!("error: {err}");
            return;
        }
    };

    let clock = MediaClock::new();
    let mut cursor = lyrics.cursor();
    let mut last: Option<usize> = None;
    let deadline = seconds.map(|s| Instant::now() + Duration::from_secs(s));
    let mut announced_wait = false;

    println!("following the system media session, ctrl-c to stop");
    loop {
        if let Some(deadline) = deadline {
            if Instant::now() >= deadline {
                break;
            }
        }

        match events.recv_timeout(Duration::from_millis(50)) {
            Ok(Event::Session(info)) => {
                let title = if info.title.is_empty() {
                    "(untitled)"
                } else {
                    &info.title
                };
                println!("now playing: {title} / {}", info.artist);
            }
            Ok(Event::Position {
                position_ms,
                updated_filetime,
                playing,
                rate,
            }) => {
                let age_us = age_us_from(updated_filetime, filetime_now());
                clock.observe_age(position_ms, age_us, playing, rate);
            }
            Ok(Event::Artwork { id, bytes }) => {
                println!("artwork: {id} ({} bytes)", bytes.len());
            }
            Ok(Event::Closed) => {
                println!("session closed");
                break;
            }
            Ok(Event::Error(message)) => eprintln!("watcher: {message}"),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }

        if !clock.is_ready() {
            if !announced_wait {
                println!("waiting for playback...");
                announced_wait = true;
            }
            continue;
        }

        let now = clock.position_ms();
        let idx = cursor.active(&lyrics.lines, now);
        // A steady line falls through to the sleep below; only a new one prints.
        if idx != last {
            if let Some(line_index) = idx {
                last = idx;
                let line = &lyrics.lines[line_index];
                // Timestamp-only lines mark instrumental gaps; they end the
                // previous line but have nothing to display.
                if line.text.trim().is_empty() {
                    continue;
                }
                println!("[{:>8.3}s] {}", now as f64 / 1000.0, line.text);
                if let Some(translation) = &line.translation {
                    println!("            {translation}");
                }
                if digest {
                    println!(
                        "{}",
                        build_scene(lyrics, now, vertical)
                            .digest()
                            .lines()
                            .next()
                            .unwrap_or("")
                    );
                }
            }
        }
    }

    watcher.stop();
}

#[cfg(not(windows))]
fn follow(_lyrics: &Lyrics, _digest: bool, _seconds: Option<u64>, _vertical: bool) {
    eprintln!("error: --follow needs the Windows media session APIs");
}

fn bar(progress: f32, width: usize) -> String {
    let filled = (progress.clamp(0.0, 1.0) * width as f32).round() as usize;
    let mut out = String::with_capacity(width);
    for i in 0..width {
        out.push(if i < filled { '#' } else { '.' });
    }
    out
}

fn timecode(ms: i64) -> String {
    let ms = ms.max(0);
    let minutes = ms / 60_000;
    let seconds = (ms % 60_000) / 1_000;
    let millis = ms % 1_000;
    format!("{minutes:02}:{seconds:02}.{millis:03}")
}
