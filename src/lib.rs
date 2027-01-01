//! Local shop inventory. The server owns stock; clients submit explicit changes.
pub mod api;
pub mod assets;
pub mod catalog;
pub mod error;
pub mod fusion;
pub mod haas;
pub mod model;
pub mod ramp;
pub mod store;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod support;

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Stable identifiers for idempotency and for opaque source references.
pub fn digest(bytes: impl AsRef<[u8]>) -> String {
    use sha2::{Digest, Sha256};
    hex_digest(&Sha256::digest(bytes))
}

fn hex_digest(bytes: &[u8]) -> String {
    bytes
        .iter()
        .fold(String::with_capacity(64), |mut out, byte| {
            use std::fmt::Write;
            let _ = write!(out, "{byte:02x}");
            out
        })
}
