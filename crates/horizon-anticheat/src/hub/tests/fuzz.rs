//! The hub fuzz tests live in `src/tests/fuzz.rs` (the engine's test inclusion of `hub.rs`
//! resolves `mod fuzz` there); this shim is the same file for this crate's own test build.
include!("../../tests/fuzz.rs");
