//! Minimal PNG writer.
//!
//! Only what the project needs: 8-bit RGBA, no interlacing, deflate stored
//! blocks. Output is larger than a real encoder would produce, which is fine for
//! frame dumps and golden images, and it keeps the crate dependency-free.

use std::io;

const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

fn crc_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    for (n, slot) in table.iter_mut().enumerate() {
        let mut c = n as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    table
}

fn crc32(data: &[u8], table: &[u32; 256]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for byte in data {
        crc = table[((crc ^ u32::from(*byte)) & 0xFF) as usize] ^ (crc >> 8);
    }
    !crc
}

fn adler32(data: &[u8]) -> u32 {
    let mut a = 1u32;
    let mut b = 0u32;
    for byte in data {
        a = (a + u32::from(*byte)) % 65521;
        b = (b + a) % 65521;
    }
    (b << 16) | a
}

fn chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8], table: &[u32; 256]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let start = out.len();
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let crc = crc32(&out[start..], table);
    out.extend_from_slice(&crc.to_be_bytes());
}

/// Wrap payload in a zlib stream using stored (uncompressed) deflate blocks.
fn zlib_store(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 64);
    out.extend_from_slice(&[0x78, 0x01]);
    if data.is_empty() {
        out.extend_from_slice(&[0x01, 0x00, 0x00, 0xFF, 0xFF]);
    } else {
        let mut chunks = data.chunks(65_535).peekable();
        while let Some(piece) = chunks.next() {
            let last = chunks.peek().is_none();
            out.push(if last { 0x01 } else { 0x00 });
            let len = piece.len() as u16;
            out.extend_from_slice(&len.to_le_bytes());
            out.extend_from_slice(&(!len).to_le_bytes());
            out.extend_from_slice(piece);
        }
    }
    out.extend_from_slice(&adler32(data).to_be_bytes());
    out
}

/// Encode an 8-bit RGBA buffer as a PNG byte stream.
pub fn encode(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let table = crc_table();
    let stride = (width as usize) * 4;
    let mut raw = Vec::with_capacity((stride + 1) * height as usize);
    for y in 0..height as usize {
        raw.push(0); // filter: none
        let start = y * stride;
        let end = (start + stride).min(rgba.len());
        raw.extend_from_slice(&rgba[start..end]);
        raw.resize((y + 1) * (stride + 1), 0);
    }

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]); // 8-bit, RGBA, deflate, no filter, no interlace

    let mut out = Vec::with_capacity(raw.len() + 128);
    out.extend_from_slice(&SIGNATURE);
    chunk(&mut out, b"IHDR", &ihdr, &table);
    chunk(&mut out, b"IDAT", &zlib_store(&raw), &table);
    chunk(&mut out, b"IEND", &[], &table);
    out
}

/// Encode and write to disk.
pub fn write_file(
    path: impl AsRef<std::path::Path>,
    width: u32,
    height: u32,
    rgba: &[u8],
) -> io::Result<()> {
    std::fs::write(path, encode(width, height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(x: u8, y: u8) -> Vec<u8> {
        vec![x, y, 128, 255]
    }

    #[test]
    fn output_starts_with_the_signature() {
        let data = encode(1, 1, &pixel(255, 0));
        assert_eq!(&data[..8], &SIGNATURE);
    }

    #[test]
    fn header_carries_dimensions_and_format() {
        let data = encode(7, 3, &[0u8; 7 * 3 * 4]);
        let width = u32::from_be_bytes([data[16], data[17], data[18], data[19]]);
        let height = u32::from_be_bytes([data[20], data[21], data[22], data[23]]);
        assert_eq!((width, height), (7, 3));
        assert_eq!(data[24], 8);
        assert_eq!(data[25], 6);
    }

    #[test]
    fn crc_matches_known_value() {
        let table = crc_table();
        // CRC32 of "123456789" is 0xCBF43926.
        assert_eq!(crc32(b"123456789", &table), 0xCBF4_3926);
    }

    #[test]
    fn adler_matches_known_value() {
        // zlib's example: adler32("Wikipedia") == 0x11E60398.
        assert_eq!(adler32(b"Wikipedia"), 0x11E6_0398);
    }

    #[test]
    fn large_images_span_multiple_blocks() {
        let pixels = vec![0xABu8; 200 * 200 * 4];
        let data = encode(200, 200, &pixels);
        assert!(data.len() > 200 * 200 * 4);
        assert_eq!(&data[data.len() - 8..data.len() - 4], b"IEND");
    }

    #[test]
    fn zero_sized_input_does_not_panic() {
        let data = encode(0, 0, &[]);
        assert_eq!(&data[..8], &SIGNATURE);
    }
}
