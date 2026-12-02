//! Minimal HTTP GET abstraction.
//!
//! The resolver only needs one request type, so it owns the trait instead of
//! pulling in an HTTP stack. The Windows implementation uses WinHTTP, which
//! brings TLS with it and needs no C toolchain (the rustls path does, and this
//! machine's MSVC cannot compile C).

/// A completed response.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Response {
    pub status: u16,
    pub body: String,
}

/// Anything that can fetch a URL.
pub trait HttpGet: Send + Sync {
    fn get(&self, url: &str) -> Result<Response, String>;

    /// Whether [`HttpGet::post_form`] does anything but fail.
    ///
    /// A provider that needs POST asks first, so a transport that only does GET
    /// leaves the chain to the next source instead of failing the lookup.
    fn can_post(&self) -> bool {
        false
    }

    /// POST an `application/x-www-form-urlencoded` body.
    ///
    /// The transport that only does GET returns an error rather than silently
    /// degrading, so a provider that needs POST fails loudly.
    fn post_form(&self, _url: &str, _body: &str) -> Result<Response, String> {
        Err("this transport cannot POST".to_string())
    }

    /// GET with extra headers, which some providers check before answering.
    fn get_with(&self, url: &str, _headers: &[(&str, &str)]) -> Result<Response, String> {
        self.get(url)
    }

    /// POST with extra headers, which some providers check before answering.
    fn post_form_with(
        &self,
        url: &str,
        body: &str,
        _headers: &[(&str, &str)],
    ) -> Result<Response, String> {
        self.post_form(url, body)
    }
}

/// Percent-encode everything outside the unreserved set.
pub fn encode_component(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 3);
    for byte in input.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_reserved_characters() {
        assert_eq!(encode_component("Cruel Summer"), "Cruel%20Summer");
        assert_eq!(encode_component("a&b=c"), "a%26b%3Dc");
    }

    #[test]
    fn encodes_utf8_as_bytes() {
        // 周 is E5 91 A8 in UTF-8.
        assert_eq!(encode_component("周"), "%E5%91%A8");
    }

    #[test]
    fn leaves_unreserved_alone() {
        assert_eq!(encode_component("a-b_c.d~e"), "a-b_c.d~e");
    }
}
