//! QQ Music's DES, which is not standard DES.
//!
//! A port of `DESHelper.cs` from `WXRIW/QQMusicDecoder` (MIT), which adapts
//! Brad Conte's public-domain `des.c` to QQ's S-boxes and bit order. It is
//! deliberately not standard DES, and only QQ's lyric payloads are supposed to
//! come out of it. The port is checked against the reference implementation
//! directly: encrypting `12345678` under QQ's key yields `015ea69c23303cee` in
//! both.
//!
//! It lives here because the standard `des` crate produces garbage on a real
//! EQRC payload — verified against `lyric_download.fcg`, where the crate's
//! TripleDES decrypted to high-entropy bytes and this one decrypted to a zlib
//! stream.

mod des;

/// The 24-byte key QQ ships in its client.
pub const QQ_KEY: &[u8; 24] = b"!@#)(*$%123ZXC!@!@#)(NHL";

/// Triple DES with QQ's variant.
pub struct TripleQdes {
    schedule: [[[u8; 6]; 16]; 3],
}

impl TripleQdes {
    pub fn new(key: &[u8], decrypt: bool) -> Self {
        let mode = if decrypt {
            des::DesMode::Decrypt
        } else {
            des::DesMode::Encrypt
        };
        Self {
            schedule: des::three_des_key_setup(key, mode),
        }
    }

    pub fn crypt(&self, block: &mut [u8; 8]) {
        des::three_des_crypt(block, &self.schedule);
    }
}
