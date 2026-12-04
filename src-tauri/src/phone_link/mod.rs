//! Desktop side of the phone link (SPEC-35 Phase 1a). Separate from KVM: own identity,
//! trust store, port and ALPN.
pub mod pairing;
pub mod server;
pub mod store;
#[cfg(test)]
mod tests;
