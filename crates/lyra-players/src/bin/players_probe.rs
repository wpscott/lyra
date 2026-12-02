//! Prints what the memory readers see, for verifying against a running player.
//!
//! ```text
//! players-probe            read each player once
//! players-probe kugou      read one player
//! players-probe --watch 5  read every second for five seconds
//! ```

use std::time::{Duration, Instant};

use lyra_players::{attach, Player};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let watch = args
        .iter()
        .position(|a| a == "--watch")
        .and_then(|i| args.get(i + 1))
        .and_then(|s| s.parse::<u64>().ok());

    let wanted: Vec<Player> = match args
        .iter()
        .find(|a| !a.starts_with("--"))
        .map(|s| s.as_str())
    {
        Some("kugou") => vec![Player::KuGou],
        Some("netease") => vec![Player::NetEase],
        Some("--watch") => vec![Player::NetEase, Player::KuGou],
        _ => vec![Player::NetEase, Player::KuGou],
    };

    #[cfg(windows)]
    {
        let (count, names) = lyra_players::debug_visibility();
        println!("visible processes: {count}, player-like: {names:?}");
    }

    let deadline = watch.map(|s| Instant::now() + Duration::from_secs(s));
    loop {
        for player in &wanted {
            match attach(*player) {
                Ok(mut reader) => match reader.read() {
                    Ok(timeline) => println!(
                        "{:<8} position={:.3}s duration={:?} playing={} plausible={}",
                        player.name(),
                        timeline.position_ms as f64 / 1000.0,
                        timeline.duration_ms.map(|d| d as f64 / 1000.0),
                        timeline.playing,
                        timeline.is_plausible()
                    ),
                    Err(message) => println!("{:<8} read failed: {message}", player.name()),
                },
                Err(message) => println!("{:<8} attach failed: {message}", player.name()),
            }
        }
        match deadline {
            Some(deadline) if Instant::now() + Duration::from_secs(1) < deadline => {
                println!("---");
                std::thread::sleep(Duration::from_secs(1));
            }
            Some(_) => break,
            None => break,
        }
    }
}
