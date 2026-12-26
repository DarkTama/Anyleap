//! The Money engine shared by the desktop and the phone (SPEC-35 Phase 3): rules, notification
//! parsing, transfer matching and the stored data types. No I/O, no clock, no platform code.

pub mod book;
pub mod import;
pub mod manual;
pub mod matching;
pub mod parse;
pub mod retention;
pub mod rules;
pub mod summary;
pub mod types;
pub mod wire;

use sha2::{Digest, Sha256};

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub(crate) fn sha256_hex_parts(parts: &[&[u8]]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update(part);
    }
    hex_encode(&hasher.finalize())
}
#[cfg(test)]
mod book_tests;
#[cfg(test)]
mod import_tests;
#[cfg(test)]
mod manual_tests;
#[cfg(test)]
mod tests;
