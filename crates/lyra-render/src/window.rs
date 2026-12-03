//! Layered-window presentation.
//!
//! The canvas is premultiplied BGRA, which is exactly what
//! `UpdateLayeredWindow(ULW_ALPHA)` wants, so presentation is a memcpy into a
//! top-down DIB plus one call per frame. No GPU, no DirectComposition, and no
//! dependency beyond `user32` and `gdi32`.
//!
//! This is the fallback path from the design: it works over remote sessions and
//! on adapters where DirectComposition is unavailable. A D3D11 backend can later
//! replace `update` without touching the frame production.

#![cfg(windows)]
#![allow(unsafe_code)]

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HMODULE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::{
    GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
    GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetSystemMetrics, IsWindow,
    PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, UnregisterClassW,
    UpdateLayeredWindow, MSG, PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, ULW_ALPHA,
    WINDOW_EX_STYLE, WINDOW_STYLE, WM_QUIT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const AC_SRC_OVER: u8 = 0x00;
const AC_SRC_ALPHA: u8 = 0x01;
const CLASS_NAME: PCWSTR = w!("lyra_overlay_window");

/// A monitor's work area, in physical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MonitorInfo {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
    pub primary: bool,
}

/// The connected monitors, primary first.
pub fn monitors() -> Vec<MonitorInfo> {
    use windows::Win32::Foundation::{BOOL, RECT};
    use windows::Win32::Graphics::Gdi::{
        EnumDisplayMonitors, GetMonitorInfoW, HMONITOR, MONITORINFO,
    };

    /// `MONITORINFOF_PRIMARY`; the crate exposes the struct but not this flag.
    const MONITORINFOF_PRIMARY: u32 = 0x1;

    unsafe extern "system" fn collect(
        monitor: HMONITOR,
        _dc: HDC,
        _rect: *mut RECT,
        data: LPARAM,
    ) -> BOOL {
        let list = &mut *(data.0 as *mut Vec<MonitorInfo>);
        let mut info = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(monitor, &mut info).as_bool() {
            list.push(MonitorInfo {
                left: info.rcWork.left,
                top: info.rcWork.top,
                width: info.rcWork.right - info.rcWork.left,
                height: info.rcWork.bottom - info.rcWork.top,
                primary: info.dwFlags & MONITORINFOF_PRIMARY != 0,
            });
        }
        BOOL(1)
    }

    let mut list: Vec<MonitorInfo> = Vec::new();
    unsafe {
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect),
            LPARAM(&mut list as *mut _ as isize),
        );
    }

    // Put the primary monitor first, then keep a stable order so `--monitor 1`
    // means the same screen on every run.
    list.sort_by_key(|monitor| (!monitor.primary, monitor.top, monitor.left));
    list
}

/// The overlay windows of this module that exist right now.
///
/// They share one window class, and whoever loads this code as a DLL may unload
/// it again. Windows keeps a class for as long as the process lives, so the last
/// window takes it along: what stayed behind would point to code that is gone, and
/// the next DLL to be loaded would open its window with it.
static WINDOWS: Mutex<usize> = Mutex::new(0);

fn open_windows() -> MutexGuard<'static, usize> {
    WINDOWS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The program or DLL that this code is part of, which owns the window class.
fn this_module() -> Result<HINSTANCE, String> {
    let mut module = HMODULE::default();
    let here = PCWSTR(wndproc as *const u16);
    let flags =
        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT;
    unsafe { GetModuleHandleExW(flags, here, &mut module) }
        .map_err(|e| format!("GetModuleHandleEx: {e}"))?;
    Ok(module.into())
}

/// The bitmap that a frame is copied into, and the device context it is read from.
struct Surface {
    dc: HDC,
    dib: HBITMAP,
    bits: *mut c_void,
    old: HGDIOBJ,
}

impl Surface {
    fn new(width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            let screen_dc = GetDC(None);
            let dc = CreateCompatibleDC(screen_dc);
            ReleaseDC(None, screen_dc);
            if dc.is_invalid() {
                return Err("CreateCompatibleDC failed".into());
            }

            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    // Negative height means a top-down DIB, matching our row order.
                    biHeight: -(height as i32),
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let dib = match CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(dib) if !bits.is_null() => dib,
                failed => {
                    let _ = DeleteDC(dc);
                    return Err(match failed {
                        Ok(_) => "CreateDIBSection produced no pixels".into(),
                        Err(e) => format!("CreateDIBSection: {e}"),
                    });
                }
            };
            let old = SelectObject(dc, dib);
            Ok(Self { dc, dib, bits, old })
        }
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.dib);
            let _ = DeleteDC(self.dc);
        }
    }
}

/// A borderless, click-through, always-on-top window that shows a BGRA surface.
pub struct Overlay {
    hwnd: HWND,
    module: HINSTANCE,
    width: u32,
    height: u32,
    surface: Surface,
}

// The GDI handles are only touched from the owning thread.
unsafe impl Send for Overlay {}

impl Overlay {
    /// Create the window, centred horizontally, its top at `top_fraction` of the
    /// primary monitor height.
    pub fn new(width: u32, height: u32, top_fraction: f32) -> Result<Self, String> {
        Self::on_monitor(width, height, top_fraction, 0)
    }

    /// Create the window on monitor `index`, centred horizontally, its top at
    /// `top_fraction` of that monitor work area. Out of range falls back to the
    /// primary monitor.
    pub fn on_monitor(
        width: u32,
        height: u32,
        top_fraction: f32,
        index: u32,
    ) -> Result<Self, String> {
        // The bitmap first: once there is a window, nothing can fail any more.
        let surface = Surface::new(width, height)?;
        let module = this_module()?;
        unsafe {
            let monitor = monitors().get(index as usize).copied().unwrap_or_else(|| {
                // No monitor list: fall back to the whole primary screen.
                let screen_w = GetSystemMetrics(SM_CXSCREEN);
                let screen_h = GetSystemMetrics(SM_CYSCREEN);
                MonitorInfo {
                    left: 0,
                    top: 0,
                    width: screen_w,
                    height: screen_h,
                    primary: true,
                }
            });
            let screen_w = monitor.width;
            let screen_h = monitor.height;
            let x = monitor.left + ((screen_w - width as i32) / 2).max(0);
            let y = monitor.top
                + ((screen_h as f32 * top_fraction) as i32).min((screen_h - height as i32).max(0));

            let ex_style = WINDOW_EX_STYLE(
                WS_EX_LAYERED.0
                    | WS_EX_TOPMOST.0
                    | WS_EX_TOOLWINDOW.0
                    | WS_EX_NOACTIVATE.0
                    | WS_EX_TRANSPARENT.0,
            );
            let mut open = open_windows();
            if *open == 0 {
                let class = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: module,
                    lpszClassName: CLASS_NAME,
                    ..Default::default()
                };
                RegisterClassW(&class);
            }
            let hwnd = CreateWindowExW(
                ex_style,
                CLASS_NAME,
                w!("lyrics"),
                WINDOW_STYLE(WS_POPUP.0),
                x,
                y,
                width as i32,
                height as i32,
                None,
                None,
                module,
                None,
            )
            .map_err(|e| {
                if *open == 0 {
                    let _ = UnregisterClassW(CLASS_NAME, module);
                }
                format!("CreateWindowEx: {e}")
            })?;
            *open += 1;
            drop(open);

            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            Ok(Self {
                hwnd,
                module,
                width,
                height,
                surface,
            })
        }
    }

    /// Upload one premultiplied BGRA frame.
    ///
    /// # Safety contract
    /// `bgra` must be at least `width * height * 4` bytes.
    pub fn update(&self, bgra: &[u8]) -> Result<(), String> {
        let expected = self.width as usize * self.height as usize * 4;
        if bgra.len() < expected {
            return Err(format!("frame too small: {} < {expected}", bgra.len()));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.surface.bits as *mut u8, expected);

            let size = windows::Win32::Foundation::SIZE {
                cx: self.width as i32,
                cy: self.height as i32,
            };
            let src = windows::Win32::Foundation::POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA,
            };

            let screen_dc = GetDC(None);
            let result = UpdateLayeredWindow(
                self.hwnd,
                screen_dc,
                // A null destination keeps the window where it was created; passing
                // a POINT here would move it every frame.
                None,
                Some(&size),
                self.surface.dc,
                Some(&src),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen_dc);
            result.map_err(|e| format!("UpdateLayeredWindow: {e}"))
        }
    }

    /// Pump messages. Returns false once the window is gone.
    ///
    /// No key is asked for: the window never has the focus, so whatever is typed
    /// is meant for another program. The host decides when the overlay ends.
    pub fn pump(&self) -> bool {
        unsafe {
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return false;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            IsWindow(self.hwnd).as_bool()
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        let mut open = open_windows();
        *open -= 1;
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            if *open == 0 {
                let _ = UnregisterClassW(CLASS_NAME, self.module);
            }
        }
    }
}

/// Nothing is handled here. In particular no quit message is posted when the
/// window goes: it would end the next message loop of this thread, whoever's it is.
unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, message, wparam, lparam)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn monitors_lists_the_primary_first() {
        let list = monitors();
        if list.is_empty() {
            // A headless session reports no monitors, so the check cannot run.
            return;
        }
        assert!(list[0].primary, "the primary monitor sorts first");
        assert!(list[0].width > 0 && list[0].height > 0);
    }

    /// Whether this module has registered the window class.
    fn class_exists() -> bool {
        use windows::Win32::UI::WindowsAndMessaging::GetClassInfoW;

        let module = this_module().expect("this module");
        let mut class = WNDCLASSW::default();
        unsafe { GetClassInfoW(module, CLASS_NAME, &mut class) }.is_ok()
    }

    /// How many device contexts, bitmaps and the like the process has.
    fn gdi_objects() -> u32 {
        #[link(name = "user32")]
        extern "system" {
            fn GetGuiResources(process: isize, which: u32) -> u32;
        }
        // The process that asks, and `GR_GDIOBJECTS`.
        unsafe { GetGuiResources(-1, 0) }
    }

    /// One test on purpose: the windows and their class belong to the whole process.
    #[test]
    fn the_last_window_takes_the_class_along() {
        assert!(!class_exists());
        if monitors().is_empty() {
            // Nothing to show on, as in a service: the check cannot run.
            return;
        }
        let first = Overlay::new(8, 4, 0.5).expect("a window");
        assert!(class_exists());
        let frame: Vec<u8> = (0..8 * 4 * 4).collect();
        assert!(first.update(&frame).is_ok());
        let shown = first.surface.bits as *const u8;
        let shown = unsafe { std::slice::from_raw_parts(shown, frame.len()) };
        assert_eq!(shown, frame);
        assert!(first.update(&frame[1..]).is_err(), "a byte is missing");
        assert!(first.pump());

        // A frame leaves nothing behind, and neither does a window that went. Other
        // tests come and go meanwhile, so it takes many to tell.
        let before = gdi_objects();
        for _ in 0..300 {
            first.update(&frame).expect("a frame");
            drop(Surface::new(8, 4).expect("a bitmap"));
        }
        let more = gdi_objects().saturating_sub(before);
        assert!(more < 100, "{more} more than before");

        // Another engine in the same process, on a thread of its own.
        std::thread::spawn(|| {
            let second = Overlay::new(8, 4, 0.5).expect("a second window");
            assert!(second.pump());
            drop(second);
            assert!(class_exists(), "the first window still needs the class");
        })
        .join()
        .expect("the second window");
        assert!(first.pump());

        drop(first);
        assert!(!class_exists(), "the class outlives its last window");

        // The window that went must not have ended the next one's loop.
        let next = Overlay::new(8, 4, 0.5).expect("a window after the last one");
        assert!(next.pump());

        // A window that somebody closes from outside ends the loop.
        unsafe { DestroyWindow(next.hwnd()) }.expect("close it");
        assert!(!next.pump());
        drop(next);

        // A bitmap that cannot be had leaves neither a window nor a class behind.
        assert!(Overlay::new(0, 0, 0.5).is_err());
        assert_eq!(*open_windows(), 0);
        assert!(!class_exists());
    }
}
