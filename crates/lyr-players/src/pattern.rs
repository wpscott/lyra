//! Byte patterns with wildcards, used to find code that references a global.
//!
//! A pattern is written the way a disassembler shows it: two hex digits per
//! fixed byte and `?` for a wildcard. Matching is exact in length.

/// A parsed pattern: fixed bytes with a mask for the wildcards.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pattern {
    bytes: Vec<u8>,
    fixed: Vec<bool>,
}

impl Pattern {
    /// Parse `"48 8D 0D ? ? ? ? E8"`.
    pub fn parse(text: &str) -> Option<Pattern> {
        let mut bytes = Vec::new();
        let mut fixed = Vec::new();
        for part in text.split_whitespace() {
            if part == "?" || part.eq_ignore_ascii_case("??") {
                bytes.push(0);
                fixed.push(false);
            } else {
                if part.len() != 2 {
                    return None;
                }
                bytes.push(u8::from_str_radix(part, 16).ok()?);
                fixed.push(true);
            }
        }
        if bytes.is_empty() {
            return None;
        }
        Some(Pattern { bytes, fixed })
    }

    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    /// Does the pattern match `data` starting at `at`?
    pub fn matches_at(&self, data: &[u8], at: usize) -> bool {
        if at + self.len() > data.len() {
            return false;
        }
        for (index, byte) in self.bytes.iter().enumerate() {
            if self.fixed[index] && data[at + index] != *byte {
                return false;
            }
        }
        true
    }

    /// Every match, stopping once `limit` have been found.
    ///
    /// The scanners in this crate need to know whether a match is *unique*, so
    /// they ask for two. A pattern that matches anywhere else in a 40 MB module
    /// means the code around it is not the code we think it is.
    pub fn find(&self, data: &[u8], limit: usize) -> Vec<usize> {
        let mut hits = Vec::new();
        if data.len() < self.len() {
            return hits;
        }
        let first = self.bytes[0];
        let mut offset = 0;
        while offset + self.len() <= data.len() {
            match data[offset..].iter().position(|b| *b == first) {
                None => break,
                Some(skip) => {
                    offset += skip;
                    if self.matches_at(data, offset) {
                        hits.push(offset);
                        if hits.len() >= limit {
                            break;
                        }
                    }
                    offset += 1;
                }
            }
        }
        hits
    }
}

/// Resolve a RIP-relative `lea reg, [rip+disp]` to the address it points at.
///
/// `displacement_at` is the absolute address of the four-byte displacement, so
/// the result is `displacement_at + 4 + disp`, which is what the CPU computes.
pub fn resolve_rip(displacement: i32, displacement_at: usize) -> usize {
    (displacement_at as i64 + 4 + displacement as i64) as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_fixed_bytes_and_wildcards() {
        let pattern = Pattern::parse("48 8D 0D ? ? ? ? E8").expect("valid");
        assert_eq!(pattern.len(), 8);
        assert_eq!(
            pattern.find(&[0x48, 0x8D, 0x0D, 0, 0, 0, 0, 0xE8], 2),
            vec![0]
        );
    }

    #[test]
    fn rejects_nonsense() {
        assert!(Pattern::parse("4G 8D").is_none());
        assert!(Pattern::parse("").is_none());
        assert!(Pattern::parse("4").is_none());
        assert!(Pattern::parse("48 8D 0D ?? ?? E8").is_some());
    }

    #[test]
    fn finds_every_occurrence_in_order() {
        let data = [
            0xAA, 0x48, 0x8D, 0x0D, 0x00, 0x00, 0x00, 0x00, 0xE8, 0x48, 0x8D, 0x0D, 0x11, 0x22,
            0x33, 0x44, 0xE8,
        ];
        let pattern = Pattern::parse("48 8D 0D ? ? ? ? E8").unwrap();
        assert_eq!(pattern.find(&data, 5), vec![1, 9]);
        assert_eq!(pattern.find(&data, 1), vec![1]);
    }

    #[test]
    fn a_wildcard_still_requires_the_rest_to_match() {
        let data = [0x48, 0x8D, 0x0D, 0x00, 0x00, 0x00, 0x00, 0x00];
        let pattern = Pattern::parse("48 8D 0D ? ? ? ? 90").unwrap();
        assert!(pattern.find(&data, 2).is_empty());
    }

    #[test]
    fn rip_resolution_lands_after_the_instruction() {
        // disp = 0x10 at 0x1000 -> 0x1000 + 4 + 0x10
        assert_eq!(resolve_rip(0x10, 0x1000), 0x1014);
        // A negative displacement walks backwards.
        assert_eq!(resolve_rip(-0x10, 0x1010), 0x1004);
    }
}
