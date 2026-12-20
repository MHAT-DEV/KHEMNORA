//! Encrypted SQLite for KHEMNORA.
//!
//! This crate has no runtime API. Its build script compiles the SQLite3
//! Multiple Ciphers amalgamation and publishes it as the `sqlite3` native
//! library, so every `rusqlite` connection in the workspace can open plain or
//! encrypted databases and use `PRAGMA key`, `PRAGMA cipher` and
//! `PRAGMA rekey`.
//!
//! Linking this crate is what makes encryption actually available. A build
//! that omits it would still compile but every keyed open would fail.

/// Force the native library to be linked by any binary that uses this crate.
pub fn linked() {}
