//! Read-only access to another process and its modules.

#![allow(unsafe_code)]

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, MODULEENTRY32W, TH32CS_SNAPMODULE,
    TH32CS_SNAPMODULE32,
};
use windows::Win32::System::ProcessStatus::EnumProcesses;
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_VM_READ,
};

/// One loaded module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub name: String,
    pub base: usize,
    pub size: usize,
    pub path: String,
}

/// An open handle with read access.
pub struct Process {
    handle: HANDLE,
    pub pid: u32,
    pub modules: Vec<Module>,
}

impl Drop for Process {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

impl Process {
    /// Every process with this executable name, ignoring case and extension.
    ///
    /// KuGou and NetEase both run several processes and only one of them is
    /// the player, so the caller has to try each in turn.
    pub fn find_all(name: &str) -> Vec<u32> {
        let wanted = name.to_lowercase();
        let mut found = Vec::new();
        for pid in enum_pids() {
            let Some(path) = exe_name(pid) else { continue };
            if file_stem(&path) == wanted {
                found.push(pid);
            }
        }
        found
    }

    /// Open `pid` for reading and snapshot its modules.
    pub fn open(pid: u32) -> Result<Process, String> {
        unsafe {
            let handle = OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, false, pid)
                .map_err(|e| format!("cannot open pid {pid}: {e}"))?;
            let modules = modules_of(pid).map_err(|e| {
                let _ = CloseHandle(handle);
                e
            })?;
            Ok(Process {
                handle,
                pid,
                modules,
            })
        }
    }

    pub fn module(&self, name: &str) -> Option<&Module> {
        let wanted = name.to_lowercase();
        self.modules
            .iter()
            .find(|m| m.name.to_lowercase() == wanted)
    }

    /// Read `size` bytes, or `None` if the address is not mapped.
    pub fn read(&self, address: usize, size: usize) -> Option<Vec<u8>> {
        let mut buffer = vec![0u8; size];
        let mut read = 0usize;
        let ok = unsafe {
            ReadProcessMemory(
                self.handle,
                address as *const c_void,
                buffer.as_mut_ptr() as *mut c_void,
                size,
                Some(&mut read),
            )
        };
        if ok.is_err() || read != size {
            return None;
        }
        Some(buffer)
    }

    pub fn read_f64(&self, address: usize) -> Option<f64> {
        let bytes = self.read(address, 8)?;
        Some(f64::from_le_bytes(bytes.try_into().ok()?))
    }

    pub fn read_i32(&self, address: usize) -> Option<i32> {
        let bytes = self.read(address, 4)?;
        Some(i32::from_le_bytes(bytes.try_into().ok()?))
    }

    /// A pointer-sized value.
    pub fn read_ptr(&self, address: usize) -> Option<usize> {
        let bytes = self.read(address, 8)?;
        Some(u64::from_le_bytes(bytes.try_into().ok()?) as usize)
    }
}

/// Every process id, through psapi rather than a toolhelp snapshot.
pub(crate) fn enum_pids() -> Vec<u32> {
    let mut pids = vec![0u32; 4096];
    let mut needed = 0u32;
    let ok = unsafe { EnumProcesses(pids.as_mut_ptr(), (pids.len() * 4) as u32, &mut needed) };
    if ok.is_err() {
        return Vec::new();
    }
    pids.truncate((needed / 4) as usize);
    pids.retain(|pid| *pid != 0);
    pids
}

/// The executable name of a path, without its directory or extension.
pub(crate) fn file_stem(path: &str) -> String {
    let name = path.rsplit(['\\', '/']).next().unwrap_or(path);
    name.trim_end_matches(".exe")
        .trim_end_matches(".EXE")
        .to_lowercase()
}

/// The path of a process's executable, if the process can be opened.
pub(crate) fn exe_name(pid: u32) -> Option<String> {
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buffer = [0u16; 260];
        let mut size = buffer.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            windows::core::PWSTR(buffer.as_mut_ptr()),
            &mut size,
        );
        let _ = CloseHandle(handle);
        ok.ok()?;
        Some(String::from_utf16_lossy(&buffer[..size as usize]))
    }
}

fn modules_of(pid: u32) -> Result<Vec<Module>, String> {
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE | TH32CS_SNAPMODULE32, pid)
            .map_err(|e| format!("cannot snapshot modules: {e}"))?;
        let mut entry = MODULEENTRY32W {
            dwSize: std::mem::size_of::<MODULEENTRY32W>() as u32,
            ..Default::default()
        };
        let mut modules = Vec::new();
        if Module32FirstW(snapshot, &mut entry).is_ok() {
            loop {
                modules.push(Module {
                    name: wide_to_string(&entry.szModule),
                    base: entry.modBaseAddr as usize,
                    size: entry.modBaseSize as usize,
                    path: wide_to_string(&entry.szExePath),
                });
                if Module32NextW(snapshot, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snapshot);
        if modules.is_empty() {
            return Err(format!("no modules visible for pid {pid}"));
        }
        Ok(modules)
    }
}

fn wide_to_string(raw: &[u16]) -> String {
    let end = raw.iter().position(|c| *c == 0).unwrap_or(raw.len());
    String::from_utf16_lossy(&raw[..end])
}
