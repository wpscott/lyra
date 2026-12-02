//! The identity of a player build, taken from its PE headers.
//!
//! Two numbers — the linker timestamp and the image size — are enough to tell
//! one build of a DLL from another, and they cost two reads. A build that does
//! not match a known profile gets no reader at all, which is the whole point.

#![allow(unsafe_code)]

use std::io::Read;

use crate::process::Process;

/// Timestamp and image size of one module.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PeBuild {
    pub timestamp: u32,
    pub image_size: u32,
}

impl PeBuild {
    pub const fn new(timestamp: u32, image_size: u32) -> Self {
        Self {
            timestamp,
            image_size,
        }
    }
}

/// Read the identity of a module that is loaded in `process`.
pub fn loaded(process: &Process, module_base: usize) -> Option<PeBuild> {
    // e_lfanew sits at 0x3C in the DOS header.
    let dos = process.read(module_base, 0x40)?;
    let lfanew = u32::from_le_bytes(dos[0x3C..0x40].try_into().ok()?) as usize;
    // Signature (4) + FileHeader (20) + OptionalHeader; TimeDateStamp is at
    // NT+8 and SizeOfImage at NT+24+56, so 0x60 bytes cover both.
    let header = process.read(module_base.checked_add(lfanew)?, 0x60)?;
    if &header[0..4] != b"PE\0\0" {
        return None;
    }
    let timestamp = u32::from_le_bytes(header[8..12].try_into().ok()?);
    let image_size = u32::from_le_bytes(header[24 + 56..24 + 60].try_into().ok()?);
    Some(PeBuild::new(timestamp, image_size))
}

/// Read the identity of the file on disk, which differs while an update is
/// being applied.
pub fn on_disk(path: &str) -> Option<PeBuild> {
    let mut file = std::fs::File::open(path).ok()?;
    let mut dos = [0u8; 0x40];
    file.read_exact(&mut dos).ok()?;
    let lfanew = u32::from_le_bytes(dos[0x3C..0x40].try_into().ok()?) as usize;
    let mut header = [0u8; 0x60];
    file.seek_relative_to(lfanew)?;
    file.read_exact(&mut header).ok()?;
    if &header[0..4] != b"PE\0\0" {
        return None;
    }
    let timestamp = u32::from_le_bytes(header[8..12].try_into().ok()?);
    let image_size = u32::from_le_bytes(header[24 + 56..24 + 60].try_into().ok()?);
    Some(PeBuild::new(timestamp, image_size))
}

/// A tiny extension so the seek does not need a `Seek` import at every call.
trait SeekRelative {
    fn seek_relative_to(&mut self, offset: usize) -> Option<()>;
}

impl SeekRelative for std::fs::File {
    fn seek_relative_to(&mut self, offset: usize) -> Option<()> {
        use std::io::Seek;
        self.seek(std::io::SeekFrom::Start(offset as u64))
            .ok()
            .map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_build_identity_compares_by_both_numbers() {
        let build = PeBuild::new(0x6AC9_EC86, 4_587_520);
        assert_eq!(build, PeBuild::new(0x6AC9_EC86, 4_587_520));
        assert_ne!(build, PeBuild::new(0x6AC9_EC87, 4_587_520));
        assert_ne!(build, PeBuild::new(0x6AC9_EC86, 4_587_521));
    }
}
