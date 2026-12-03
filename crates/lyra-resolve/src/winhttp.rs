//! WinHTTP implementation of [`HttpGet`].
//!
//! WinHTTP brings its own TLS, so the crate needs no HTTP library and no C
//! toolchain (the rustls path needs one, and this machine's MSVC cannot compile
//! C). Every call opens its own session: lookups happen once per track, not per
//! frame, and per-request handles avoid sharing state across threads.

#![cfg(windows)]
#![allow(unsafe_code)]

use std::ffi::c_void;

use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryHeaders,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WinHttpSetTimeouts,
    WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
    WINHTTP_QUERY_FLAG_NUMBER, WINHTTP_QUERY_STATUS_CODE,
};

use crate::http::{HttpGet, Response};

const AGENT: &str = concat!("lyra/", env!("CARGO_PKG_VERSION"));
const TIMEOUT_MS: i32 = 6_000;
const MAX_BODY: usize = 8 * 1024 * 1024;

/// WinHTTP-backed fetcher.
#[derive(Debug, Default, Clone)]
pub struct WinHttp;

struct Handle(*mut c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = WinHttpCloseHandle(self.0);
        }
    }
}

impl Handle {
    fn is_null(&self) -> bool {
        self.0.is_null()
    }
}

struct Url {
    secure: bool,
    host: String,
    port: u16,
    path: String,
}

fn parse_url(url: &str) -> Result<Url, String> {
    let (secure, rest) = if let Some(rest) = url.strip_prefix("https://") {
        (true, rest)
    } else if let Some(rest) = url.strip_prefix("http://") {
        (false, rest)
    } else {
        return Err(format!("unsupported url: {url}"));
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    if authority.is_empty() {
        return Err(format!("url has no host: {url}"));
    }
    let default_port = if secure { 443 } else { 80 };
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => {
            (host.to_string(), port.parse().unwrap_or(default_port))
        }
        _ => (authority.to_string(), default_port),
    };
    Ok(Url {
        secure,
        host,
        port,
        path: path.to_string(),
    })
}

impl WinHttp {
    fn request(
        &self,
        method: PCWSTR,
        url: &str,
        body: Option<&str>,
        extra: &[(&str, &str)],
    ) -> Result<Response, String> {
        let url = parse_url(url)?;
        unsafe {
            let agent = HSTRING::from(AGENT);
            let session = Handle(WinHttpOpen(
                PCWSTR(agent.as_ptr()),
                WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
                PCWSTR::null(),
                PCWSTR::null(),
                0,
            ));
            if session.is_null() {
                return Err("WinHttpOpen failed".to_string());
            }
            let _ = WinHttpSetTimeouts(session.0, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS, TIMEOUT_MS);

            let host = HSTRING::from(url.host.as_str());
            let connect = Handle(WinHttpConnect(
                session.0,
                PCWSTR(host.as_ptr()),
                url.port,
                0,
            ));
            if connect.is_null() {
                return Err(format!("cannot connect to {}", url.host));
            }

            let path = HSTRING::from(url.path.as_str());
            let flags = if url.secure {
                WINHTTP_FLAG_SECURE
            } else {
                WINHTTP_OPEN_REQUEST_FLAGS(0)
            };
            let request = Handle(WinHttpOpenRequest(
                connect.0,
                method,
                PCWSTR(path.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                std::ptr::null(),
                flags,
            ));
            if request.is_null() {
                return Err("WinHttpOpenRequest failed".to_string());
            }
            let body_bytes = body.map(|b| b.as_bytes()).unwrap_or(&[]);

            let mut header_text = String::from("Content-Type: application/x-www-form-urlencoded");
            for (name, value) in extra {
                header_text.push_str(&format!("\r\n{name}: {value}"));
            }
            header_text.push('\0');
            let header: Vec<u16> = header_text.encode_utf16().collect();
            WinHttpSendRequest(
                request.0,
                Some(&header[..header.len() - 1]),
                if body.is_some() {
                    Some(body_bytes.as_ptr() as *const c_void)
                } else {
                    None
                },
                body_bytes.len() as u32,
                body_bytes.len() as u32,
                0,
            )
            .map_err(|e| e.to_string())?;
            WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| e.to_string())?;

            let mut status: u32 = 0;
            let mut length = std::mem::size_of::<u32>() as u32;
            let level = WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER;
            WinHttpQueryHeaders(
                request.0,
                level,
                PCWSTR::null(),
                Some(&mut status as *mut u32 as *mut c_void),
                &mut length,
                std::ptr::null_mut(),
            )
            .map_err(|e| e.to_string())?;

            let mut body = Vec::new();
            let mut chunk = vec![0u8; 16 * 1024];
            loop {
                let mut read: u32 = 0;
                WinHttpReadData(
                    request.0,
                    chunk.as_mut_ptr() as *mut c_void,
                    chunk.len() as u32,
                    &mut read,
                )
                .map_err(|e| e.to_string())?;
                if read == 0 {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > MAX_BODY {
                    return Err("response too large".to_string());
                }
            }

            Ok(Response {
                status: status as u16,
                body: String::from_utf8_lossy(&body).into_owned(),
            })
        }
    }
}

impl HttpGet for WinHttp {
    fn get(&self, url: &str) -> Result<Response, String> {
        self.request(w!("GET"), url, None, &[])
    }

    fn get_with(&self, url: &str, headers: &[(&str, &str)]) -> Result<Response, String> {
        self.request(w!("GET"), url, None, headers)
    }

    fn can_post(&self) -> bool {
        true
    }

    fn post_form(&self, url: &str, body: &str) -> Result<Response, String> {
        self.request(w!("POST"), url, Some(body), &[])
    }

    fn post_form_with(
        &self,
        url: &str,
        body: &str,
        headers: &[(&str, &str)],
    ) -> Result<Response, String> {
        self.request(w!("POST"), url, Some(body), headers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_https_urls() {
        let url = parse_url("https://lrclib.net/api/get?x=1").unwrap();
        assert!(url.secure);
        assert_eq!(url.host, "lrclib.net");
        assert_eq!(url.port, 443);
        assert_eq!(url.path, "/api/get?x=1");
    }

    #[test]
    fn parses_explicit_ports() {
        let url = parse_url("http://127.0.0.1:8765/state").unwrap();
        assert!(!url.secure);
        assert_eq!(url.port, 8765);
    }

    #[test]
    fn rejects_other_schemes() {
        assert!(parse_url("ftp://example.com/x").is_err());
        assert!(parse_url("https://").is_err());
    }

    #[test]
    fn missing_path_becomes_root() {
        let url = parse_url("https://example.com").unwrap();
        assert_eq!(url.path, "/");
    }
}
