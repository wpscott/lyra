//! KuGou's playhead.
//!
//! KuGou keeps the position in `kgplayer.dll` as a `double` of seconds, the
//! duration behind a pointer chain in `kugou.dll`, and the transport state in
//! the DirectShow graph the player hosts. None of those addresses are stable
//! across releases, so they come from a table matched by PE fingerprint: a build
//! that is not in the table gets no reader at all.

#![allow(unsafe_code)]

use crate::limits::Timeline;
use crate::pattern::{self, Pattern};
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

/// A masked instruction pattern that resolves a global at run time.
///
/// Preferred over a raw offset: the code that touches the value moves less
/// between builds than the value's slot in the data section does.
#[derive(Debug, Clone, Copy)]
struct Signature {
    pattern: &'static str,
    /// Offset of the four-byte RIP displacement inside the match.
    displacement_at: usize,
}

struct Profile {
    player: PeBuild,
    duration: PeBuild,
    layout: Layout,
    /// How to find the position at run time, preferred over the offset above.
    position_signature: Option<Signature>,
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
    // `movaps %xmm2, %xmm1; subsd [pos], %xmm1; comisd [x], %xmm1` — the
    // position read that precedes the write in both update paths.
    position_signature: Some(Signature {
        pattern: "0f 28 ca f2 0f 5c 0d ? ? ? ? 66 0f 2f 0d ? ? ? ?",
        displacement_at: 7,
    }),
}];

pub struct Reader {
    process: Process,
    layout: Layout,
    /// Absolute address of the position, from the signature when it resolves.
    position_at: usize,
    duration_base: usize,
    quartz: Option<(usize, usize)>,
    player_base: usize,
    /// How the position address was found.
    source: String,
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
                    loaded_player.timestamp,
                    loaded_player.image_size,
                    loaded_duration.timestamp,
                    loaded_duration.image_size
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

        let quartz = process
            .module(QUARTZ_MODULE)
            .map(|m: &Module| (m.base, m.size));
        let resolved = profile
            .position_signature
            .and_then(|signature| resolve_signature(&process, &player, signature));
        let (position_at, source) = match resolved {
            Some(address) => (address, format!("signature -> 0x{address:X}")),
            // A signature that no longer matches means the code moved; the
            // recorded offset may still be right for this build.
            None => (
                player.base + profile.layout.position,
                format!("offset fallback +0x{:X}", profile.layout.position),
            ),
        };

        let mut reader = Reader {
            process,
            layout: profile.layout,
            position_at,
            duration_base: duration.base,
            quartz,
            player_base: player.base,
            source,
        };
        // Only the process hosting the engine resolves both addresses; the
        // others map the same modules but answer with zeroes. Requiring a
        // duration and a plausible position is what tells them apart.
        // Only the engine process has a live graph, so a plausible position
        // plus either a duration or a resolvable graph is what identifies it.
        let first = reader.read()?;
        let has_graph = reader.playing().is_some();
        if !first.is_plausible() || (first.duration_ms.is_none() && !has_graph) {
            return Err(format!(
                "pid {pid} maps the modules but reports no timeline (position {} ms)",
                first.position_ms
            ));
        }
        Ok(reader)
    }

    fn position_ms(&self) -> Option<i64> {
        let seconds = self.process.read_f64(self.position_at)?;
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
        let graph = self
            .process
            .read_ptr(self.player_base + self.layout.graph_root)?;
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
    fn describe(&self) -> String {
        self.source.clone()
    }

    fn read(&mut self) -> Result<Timeline, String> {
        let position_ms = self
            .position_ms()
            .ok_or_else(|| "cannot read KuGou position".to_string())?;
        let duration_ms = self.duration_ms();
        let playing = self.playing().unwrap_or(true);
        Ok(Timeline {
            position_ms,
            duration_ms,
            playing,
        })
    }
}

/// Find the global a signature points at.
///
/// Every match has to resolve to the same address: a pattern that now hits two
/// different globals describes code that has changed, and guessing between them
/// would read the wrong memory.
fn resolve_signature(process: &Process, module: &Module, signature: Signature) -> Option<usize> {
    let bytes = process.read(module.base, module.size)?;
    resolve_in(&bytes, module.base, signature)
}

/// The same resolution over a buffer, so the rule can be tested without a
/// process to read.
fn resolve_in(bytes: &[u8], base: usize, signature: Signature) -> Option<usize> {
    let pattern = Pattern::parse(signature.pattern)?;
    let mut resolved: Option<usize> = None;
    for hit in pattern.find(bytes, 16) {
        let at = hit + signature.displacement_at;
        let displacement = i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?);
        let target = pattern::resolve_rip(displacement, base + at);
        match resolved {
            None => resolved = Some(target),
            Some(existing) if existing != target => return None,
            _ => {}
        }
    }
    resolved
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two copies of `movaps; subsd [rip+X]; comisd [rip+Y]`, as the two update
    /// paths in the player contain.
    fn module_with(displacements: &[i32]) -> Vec<u8> {
        let mut bytes = vec![0u8; 64];
        let mut at = 0;
        for displacement in displacements {
            let start = at;
            bytes[at..at + 7].copy_from_slice(&[0x0f, 0x28, 0xca, 0xf2, 0x0f, 0x5c, 0x0d]);
            // Displacement is relative to the end of the instruction, which the
            // pattern's seventh byte begins.
            let displacement_at = start + 7;
            let patch = (*displacement as i64 - (displacement_at as i64 + 4)) as i32;
            bytes[displacement_at..displacement_at + 4].copy_from_slice(&patch.to_le_bytes());
            bytes[displacement_at + 4..displacement_at + 10]
                .copy_from_slice(&[0x66, 0x0f, 0x2f, 0x0d, 0, 0]);
            at += 32;
        }
        bytes
    }

    const SIG: Signature = Signature {
        pattern: "0f 28 ca f2 0f 5c 0d ? ? ? ? 66 0f 2f 0d ? ? ? ?",
        displacement_at: 7,
    };

    #[test]
    fn every_match_may_point_at_the_same_global() {
        let bytes = module_with(&[100, 100]);
        assert_eq!(resolve_in(&bytes, 0, SIG), Some(100));
    }

    #[test]
    fn disagreeing_matches_are_refused() {
        let bytes = module_with(&[100, 200]);
        assert_eq!(resolve_in(&bytes, 0, SIG), None);
    }

    #[test]
    fn no_match_resolves_to_nothing() {
        assert_eq!(resolve_in(&[0u8; 64], 0, SIG), None);
    }

    #[test]
    fn the_base_is_added_to_the_displacement() {
        let bytes = module_with(&[100]);
        assert_eq!(resolve_in(&bytes, 0x1000, SIG), Some(0x1000 + 100));
    }
}
