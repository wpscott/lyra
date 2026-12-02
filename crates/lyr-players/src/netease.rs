//! NetEase's playhead.
//!
//! NetEase keeps no stable offsets, so this reader scans `cloudmusic.dll` for
//! the two instructions that reference the player singleton and the schedule
//! global, and resolves them the way the CPU would. Each pattern has to match
//! exactly once, and the loaded module has to match the copy on disk.

#![allow(unsafe_code)]

use crate::limits::Timeline;
use crate::pattern::{resolve_rip, Pattern};
use crate::pe;
use crate::process::Process;
use crate::TimelineReader;

const MODULE: &str = "cloudmusic.dll";

/// `lea rcx, [rip+disp]` followed by a call, three times over: the player singleton.
const PLAYER_PATTERN: &str = "48 8D 0D ? ? ? ? E8 ? ? ? ? 48 8D 0D ? ? ? ? E8 ? ? ? ? 90 48 8D 0D ? ? ? ? E8 ? ? ? ? 48 8D 05 ? ? ? ? 48 8D A5 ? ? ? ? 5F 5D C3 CC CC CC CC CC 48 89 4C 24 ? 55 57 48 81 EC ? ? ? ? 48 8D 6C 24 ? 48 8D 7C 24";

/// Compares the schedule global against two constants in a row.
const SCHEDULE_PATTERN: &str = "66 0F 2E 0D ? ? ? ? 7A ? 75 ? 66 0F 2E 15";

// Offsets inside the player singleton, from the reference implementation.
const DURATION_OFFSET: usize = 0xa8;
const STATUS_OFFSET: usize = 0x60;

pub struct Reader {
    process: Process,
    player: usize,
    schedule: usize,
}

impl Reader {
    pub fn attach() -> Result<Reader, String> {
        let pids = Process::find_all("cloudmusic");
        if pids.is_empty() {
            return Err("NetEase is not running".to_string());
        }
        let mut last = String::new();
        for pid in pids {
            match Reader::attach_pid(pid) {
                Ok(reader) => return Ok(reader),
                Err(message) => last = message,
            }
        }
        Err(last)
    }

    fn attach_pid(pid: u32) -> Result<Reader, String> {
        let process = Process::open(pid)?;
        let module = process
            .module(MODULE)
            .ok_or_else(|| format!("pid {pid} has no {MODULE}"))?
            .clone();

        // A client mid-update has a different file than image; the code we are
        // about to scan is not the code the patterns were written for.
        if let (Some(loaded), Some(on_disk)) =
            (pe::loaded(&process, module.base), pe::on_disk(&module.path))
        {
            if loaded != on_disk {
                return Err(format!("{MODULE} is being updated"));
            }
        }

        let bytes = process
            .read(module.base, module.size)
            .ok_or_else(|| format!("cannot read {MODULE}"))?;

        let player = unique(&bytes, PLAYER_PATTERN, "AudioPlayer")?;
        let schedule = unique(&bytes, SCHEDULE_PATTERN, "AudioSchedule")?;

        let player = rip(&process, module.base, player, 3)?;
        let schedule = rip(&process, module.base, schedule, 4)?;

        let mut reader = Reader {
            process,
            player,
            schedule,
        };
        reader.read_player()?;
        Ok(reader)
    }

    fn read_player(&mut self) -> Result<Timeline, String> {
        self.read()
    }
}

fn unique(bytes: &[u8], pattern: &str, what: &str) -> Result<usize, String> {
    let parsed = Pattern::parse(pattern).ok_or_else(|| format!("bad pattern for {what}"))?;
    let hits = parsed.find(bytes, 2);
    match hits.len() {
        1 => Ok(hits[0]),
        0 => Err(format!("{what} pattern did not match")),
        _ => Err(format!("{what} pattern is not unique")),
    }
}

fn rip(
    process: &Process,
    base: usize,
    offset: usize,
    displacement_offset: usize,
) -> Result<usize, String> {
    let address = base + offset + displacement_offset;
    let bytes = process
        .read(address, 4)
        .ok_or_else(|| "cannot read the displacement".to_string())?;
    let displacement = i32::from_le_bytes(bytes.try_into().map_err(|_| "short read")?);
    Ok(resolve_rip(displacement, address))
}

impl TimelineReader for Reader {
    fn read(&mut self) -> Result<Timeline, String> {
        // NetEase counts a schedule of seconds, like the reference does.
        let seconds = self
            .process
            .read_f64(self.schedule)
            .ok_or_else(|| "cannot read the NetEase schedule".to_string())?;
        if !seconds.is_finite() || seconds < 0.0 {
            return Err("NetEase reported an impossible position".to_string());
        }

        let duration_ms = self
            .process
            .read_f64(self.player + DURATION_OFFSET)
            .filter(|d| d.is_finite() && *d > 0.0)
            .map(|d| (d * 1000.0).round() as i64);

        let status = self
            .process
            .read_i32(self.player + STATUS_OFFSET)
            .unwrap_or(1);
        Ok(Timeline {
            position_ms: (seconds * 1000.0).round() as i64,
            duration_ms,
            playing: status == 1,
        })
    }
}
