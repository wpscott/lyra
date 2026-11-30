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

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, BLENDFUNCTION, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DispatchMessageW, GetSystemMetrics,
    PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, UpdateLayeredWindow, MSG,
    PM_REMOVE, SM_CXSCREEN, SM_CYSCREEN, SW_SHOWNOACTIVATE, ULW_ALPHA, WINDOW_EX_STYLE,
    WINDOW_STYLE, WM_DESTROY, WM_QUIT, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

const VK_ESCAPE: i32 = 0x1B;
const AC_SRC_OVER: u8 = 0x00;
const AC_SRC_ALPHA: u8 = 0x01;
const CLASS_NAME: PCWSTR = w!("lyric_overlay_window");

/// A borderless, click-through, always-on-top window that shows a BGRA surface.
pub struct Overlay {
    hwnd: HWND,
    width: u32,
    height: u32,
    mem_dc: HDC,
    dib: HBITMAP,
    bits: *mut c_void,
    old: HGDIOBJ,
}

// The GDI handles are only touched from the owning thread.
unsafe impl Send for Overlay {}

impl Overlay {
    /// Create the window, centred horizontally, its top at `top_fraction` of the
    /// primary monitor height.
    pub fn new(width: u32, height: u32, top_fraction: f32) -> Result<Self, String> {
        unsafe {
            let instance = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandle: {e}"))?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: instance.into(),
                lpszClassName: CLASS_NAME,
                ..Default::default()
            };
            // A second registration for the same class fails harmlessly.
            RegisterClassW(&class);

            let screen_w = GetSystemMetrics(SM_CXSCREEN);
            let screen_h = GetSystemMetrics(SM_CYSCREEN);
            let x = ((screen_w - width as i32) / 2).max(0);
            let y = ((screen_h as f32 * top_fraction) as i32).min((screen_h - height as i32).max(0));

            let ex_style = WINDOW_EX_STYLE(
                WS_EX_LAYERED.0
                    | WS_EX_TOPMOST.0
                    | WS_EX_TOOLWINDOW.0
                    | WS_EX_NOACTIVATE.0
                    | WS_EX_TRANSPARENT.0,
            );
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
                instance,
                None,
            )
            .map_err(|e| format!("CreateWindowEx: {e}"))?;

            let screen_dc = GetDC(None);
            let mem_dc = CreateCompatibleDC(screen_dc);
            ReleaseDC(None, screen_dc);
            if mem_dc.is_invalid() {
                return Err("CreateCompatibleDC failed".into());
            }

            let mut info = BITMAPINFO::default();
            info.bmiHeader = BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                // Negative height means a top-down DIB, matching our row order.
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let mut bits: *mut c_void = std::ptr::null_mut();
            let dib = CreateDIBSection(mem_dc, &info, DIB_RGB_COLORS, &mut bits, None, 0)
                .map_err(|e| format!("CreateDIBSection: {e}"))?;
            if bits.is_null() {
                return Err("CreateDIBSection produced no pixels".into());
            }
            let old = SelectObject(mem_dc, dib);

            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

            Ok(Self { hwnd, width, height, mem_dc, dib, bits, old })
        }
    }

    /// Upload one premultiplied BGRA frame.
    ///
    /// # Safety contract
    /// `bgra` must be at least `width * height * 4` bytes.
    pub fn update(&self, bgra: &[u8]) -> Result<(), String> {
        let expected = (self.width * self.height * 4) as usize;
        if bgra.len() < expected {
            return Err(format!("frame too small: {} < {expected}", bgra.len()));
        }
        unsafe {
            std::ptr::copy_nonoverlapping(bgra.as_ptr(), self.bits as *mut u8, expected);

            let mut size = windows::Win32::Foundation::SIZE {
                cx: self.width as i32,
                cy: self.height as i32,
            };
            let mut src = windows::Win32::Foundation::POINT { x: 0, y: 0 };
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
                Some(&mut size),
                self.mem_dc,
                Some(&mut src),
                windows::Win32::Foundation::COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            ReleaseDC(None, screen_dc);
            result.map_err(|e| format!("UpdateLayeredWindow: {e}"))
        }
    }

    /// Pump messages. Returns false once the window is gone or Esc is pressed.
    pub fn pump(&self) -> bool {
        unsafe {
            if GetAsyncKeyState(VK_ESCAPE) < 0 {
                return false;
            }
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    return false;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            true
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.mem_dc, self.old);
            let _ = DeleteObject(self.dib);
            let _ = DeleteDC(self.mem_dc);
            let _ = windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn wndproc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if message == WM_DESTROY {
        windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
        return LRESULT(0);
    }
    DefWindowProcW(hwnd, message, wparam, lparam)
}
