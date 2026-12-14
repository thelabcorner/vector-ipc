//! Raw FFI bindings for VectorIPC C ABI v1 (`VIPC/1.0`).
//!
//! Thin `-sys` layer over the vendored, pinned native sources in
//! `vendor/` (upstream tag `v0.1.3`, digest-verified by `build.rs`).
//! All declarations live in [`raw`]; this module is wiring only.
//!
//! The crate owns no protocol, product, or lifecycle policy:
//! operation IDs (`>= 0x100` are application-owned), payload schemas,
//! handshake/authentication, and thread ownership stay with the
//! consumer, exactly as with the C and C++17 surfaces. The
//! ExtendScript ExternalObject adapter is not part of this crate.

pub mod raw;

pub use raw::*;
