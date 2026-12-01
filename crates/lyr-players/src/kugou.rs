//! KuGou's playhead.
//!
//! KuGou keeps the position in `kgplayer.dll` as a `double` of seconds, the
//! duration behind a pointer chain in `kugou.dll`, and the transport state in
//! the DirectShow graph the player hosts. None of those addresses are stable
//! across releases, so they come from a table matched by PE fingerprint: a build
//! that is not in the table gets no reader at all.

#![allow(unsafe_code)]

use crate::limits::Timeline;
use crate::pe::{self, PeBuild};
use crate::process::{Module, Process};
use crate::TimelineReader;

const PLAYER_MODULE: &str = "kgplayer.dll";
const DURATION_MODULE: &str = "kugou.dll";
const QUARTZ_MODULE: &str = "quartz.dll";

/// Where one verified build keeps its numbers.
#[derive(Debug, Clone, Copy)]
struct Layout {
    /// `double` seconds, relative to the player module.
    position: usize,
    /// Root of the duration chain, relative to the duration module.
    duration_root: usize,
    /// Offsets applied to each pointer in turn.
    duration_chain: &'static [usize],
    /// Root of the filter graph, relative to the player module.
    graph_root: usize,
    /// Duration units per second; the newest builds count milliseconds.
    units: i64,
}

struct Profile {
    player: PeBuild,
    duration: PeBuild,
    layout: Layout,
}

/// Verified builds. The fingerprints are `(TimeDateStamp, SizeOfImage)` of the
/// two modules, which change on every release.
///
/// Ported from AF Media Bar's `KuGouBuildProfile.cs`, which lists the same two
/// here plus two older file-version entries this port does not carry.
const PROFILES: &[Profile] = &[Profile {
    player: PeBuild::new(0x6AC9_EC86, 4_587_520),
    duration: PeBuild::new(0x6AE2_B74C, 39_858_176),
    layout: Layout {
        position: 0x3949F8,
        duration_root: 0x0243_63D8,
        duration_chain: &[0x30, 0x118],
        graph_root: 0x3956C8,
        units: 1000,
    },
}];

pub struct Reader {
    process: Process,
    layout: Layout,
    player_base: usize,
    duration_base: usize,
    quartz: Option<(usize, usize)>,
}

impl Reader {
    /// Find the KuGou process that maps both modules this reader needs.
    pub fn attach() -> Result<Reader, String> {
        let mut last = String::from("KuGou is not running");
        for name in ["KuGou", "KuGouMusic"] {
            for pid in Process::find_all(name) {
                match Reader::attach_pid(pid) {
                    Ok(reader) => return Ok(reader),
                    // Only the process hosting the engine has both modules; the
                    // rest are UI and helper processes and are skipped.
                    Err(message) => last = message,
                }
            }
        }
        Err(last)
    }

    fn attach_pid(pid: u32) -> Result<Reader, String> {
        let process = Process::open(pid)?;
        let player = process
            .module(PLAYER_MODULE)
            .ok_or_else(|| format!("pid {pid} has no {PLAYER_MODULE}"))?
            .clone();
        let duration = process
            .module(DURATION_MODULE)
            .ok_or_else(|| format!("pid {pid} has no {DURATION_MODULE}"))?
            .clone();

        let loaded_player = pe::loaded(&process, player.base)
            .ok_or_else(|| "cannot read kgplayer.dll headers".to_string())?;
        let loaded_duration = pe::loaded(&process, duration.base)
            .ok_or_else(|| "cannot read kugou.dll headers".to_string())?;

        let profile = PROFILES
            .iter()
            .find(|p| p.player == loaded_player && p.duration == loaded_duration)
            .ok_or_else(|| {
                format!(
                    "unknown KuGou build (kgplayer {:08x}/{} kugou {:08x}/{})",
                    loaded_player.timestamp, loaded_player.image_size,
                    loaded_duration.timestamp, loaded_duration.image_size
                )
            })?;

        // A DLL replaced on disk while the player still runs the old image means
        // an update is in flight; the offsets belong to the old build.
        for module in [&player, &duration] {
            if let Some(on_disk) = pe::on_disk(&module.path) {
                let loaded = if module.name.eq_ignore_ascii_case(PLAYER_MODULE) {
                    loaded_player
                } else {
                    loaded_duration
                };
                if on_disk != loaded {
                    return Err(format!("{} is being updated", module.name));
                }
            }
        }

        let quartz = process.module(QUARTZ_MODULE).map(|m: &Module| (m.base, m.size));
        let mut reader = Reader {
            process,
            layout: profile.layout,
            player_base: player.base,
            duration_base: duration.base,
            quartz,
        };
        // Only the process hosting the engine resolves both addresses; the
        // others map the same modules but answer with zeroes. Requiring a
        // duration and a plausible position is what tells them apart.
        let first = reader.read()?;
        if first.duration_ms.is_none() || !first.is_plausible() {
            return Err(format!(
                "pid {pid} maps the modules but reports no timeline (position {} ms)",
                first.position_ms
            ));
        }
        Ok(reader)
    }

    fn position_ms(&self) -> Option<i64> {
        let seconds = self.process.read_f64(self.player_base + self.layout.position)?;
        if !seconds.is_finite() {
            return None;
        }
        Some((seconds * 1000.0).round() as i64)
    }

    fn duration_ms(&self) -> Option<i64> {
        // Each step follows the pointer at the current address and then adds the
        // offset; the value itself is read at the end, not dereferenced again.
        let mut address = self.duration_base + self.layout.duration_root;
        for offset in self.layout.duration_chain.iter() {
            let pointer = self.process.read_ptr(address)?;
            address = pointer.checked_add(*offset)?;
        }
        let raw = self.process.read_i32(address)?;
        if raw <= 0 {
            return None;
        }
        Some(raw as i64 * 1000 / self.layout.units.max(1))
    }

    /// The DirectShow filter state: 1 paused, 2 playing.
    ///
    /// The filter object is only trusted when its vtable sits inside
    /// `quartz.dll`, which is what separates a live filter from a stale pointer.
    fn playing(&self) -> Option<bool> {
        let (quartz_base, quartz_size) = self.quartz?;
        let graph = self.process.read_ptr(self.player_base + self.layout.graph_root)?;
        let filter = self.process.read_ptr(graph.checked_add(0xC0)?)?;
        let filter = self.process.read_ptr(filter.checked_add(0xB8)?)?;
        let vtable = self.process.read_ptr(filter)?;
        if vtable < quartz_base || vtable >= quartz_base + quartz_size {
            return None;
        }
        let state = self.process.read_i32(filter.checked_add(0x28)?)?;
        Some(state == 2)
    }
}

impl TimelineReader for Reader {
    fn read(&mut self) -> Result<Timeline, String> {
        let position_ms = self.position_ms().ok_or_else(|| "cannot read KuGou position".to_string())?;
        let duration_ms = self.duration_ms();
        let playing = self.playing().unwrap_or(true);
        Ok(Timeline { position_ms, duration_ms, playing })
    }
}
