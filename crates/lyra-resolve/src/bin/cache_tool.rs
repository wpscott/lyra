//! Inspect and repair the lyric cache.
//!
//! A wrong match is worse than no match, so the cache has to be reparable by
//! hand:
//!
//! ```text
//! lyra-cache                        what the cache holds
//! lyra-cache --list                 one line per cached track
//! lyra-cache --forget "稻香"        forget a track and refuse that document again
//! lyra-cache --rejected             what has been refused
//! lyra-cache --allow "稻香"         trust that track's sources again
//! ```
//!
//! `--obs` acts on the OBS plugin's cache, which is kept apart from the
//! standalone overlay's so a repair in one does not change the other.
//!
//! `--dir` points at another cache directory entirely.

use lyra_resolve::cache::{self, DiskCache};
use lyra_resolve::memory::DEFAULT_CAPACITY;

const USAGE: &str = "\
usage: lyra-cache [--obs | --dir PATH] [COMMAND]

  (no command)      what the cache holds
  --list            one line per cached track
  --forget TEXT     forget a track and refuse that document again
  --rejected        what has been refused
  --allow TEXT      trust that track's sources again

  --obs             the cache of the OBS plugin
  --dir PATH        another cache directory";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut dir = cache::default_dir();
    let mut obs = false;
    let mut mode = Mode::Summary;
    let mut needle: Option<String> = None;

    let mut index = 0;
    while index < args.len() {
        match args[index].as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                return;
            }
            "--obs" => {
                obs = true;
                index += 1;
            }
            "--dir" => {
                let Some(path) = args.get(index + 1) else {
                    fail("--dir needs a path");
                };
                dir = Some(std::path::PathBuf::from(path));
                index += 2;
            }
            "--list" => {
                mode = Mode::List;
                index += 1;
            }
            "--rejected" => {
                mode = Mode::Rejected;
                index += 1;
            }
            "--allow" => {
                let Some(text) = args.get(index + 1) else {
                    fail("--allow needs a title, an artist or both");
                };
                needle = Some(text.clone());
                mode = Mode::Allow;
                index += 2;
            }
            "--forget" => {
                let Some(text) = args.get(index + 1) else {
                    fail("--forget needs a title, an artist or both");
                };
                needle = Some(text.clone());
                mode = Mode::Forget;
                index += 2;
            }
            other => fail(&format!("unknown argument: {other}\n\n{USAGE}")),
        }
    }

    if obs {
        dir = cache::obs_dir();
    }
    let Some(dir) = dir else {
        fail("no cache directory could be located");
    };
    let mut cache = DiskCache::open(&dir, DEFAULT_CAPACITY);

    match mode {
        Mode::Summary => {
            println!("cache: {}", dir.display());
            println!("tracks: {} of {}", cache.len(), cache.capacity());
            let rejected = cache.rejected();
            if !rejected.is_empty() {
                println!("refused documents: {}", rejected.len());
            }
        }
        Mode::List => {
            for (title, artist, source, detail) in cache.entries() {
                println!("{title} - {artist}\t{source}\t{detail}");
            }
        }
        Mode::Rejected => {
            for (title, artist, source, detail) in cache.rejected() {
                println!("{title} - {artist}\t{source}\t{detail}");
            }
        }
        Mode::Allow => {
            let Some(needle) = needle else {
                fail("nothing to allow")
            };
            let allowed = cache.allow_matching(&needle);
            if allowed.is_empty() {
                println!("nothing was refused for {needle:?}");
            }
            for (title, artist) in allowed {
                println!("allowing {title} - {artist} again");
            }
        }
        Mode::Forget => {
            let Some(needle) = needle else {
                fail("nothing to forget")
            };
            let removed = cache.remove_matching(&needle);
            if removed.is_empty() {
                println!("nothing matched {needle:?}");
            }
            for (title, artist) in removed {
                println!("forgot {title} - {artist}");
            }
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum Mode {
    Summary,
    List,
    Rejected,
    Forget,
    Allow,
}

fn fail(message: &str) -> ! {
    eprintln!("{message}");
    std::process::exit(2);
}
