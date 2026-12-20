# khemnora-sqlite

Encrypted SQLite for KHEMNORA.

This crate has no runtime API of its own. Its build script compiles the
SQLite3 Multiple Ciphers amalgamation (SQLite plus multiple cipher schemes) and
publishes it as the `sqlite3` native library that the rest of the workspace
links through `libsqlite3-sys`. Compiling and linking this crate is what makes
`PRAGMA key`, `PRAGMA cipher` and `PRAGMA rekey` available to every `rusqlite`
connection.

The build enables the SQLite features KHEMNORA relies on: FTS5, JSON, RTREE,
column metadata, `dbstat`, foreign keys by default, and memory-only temporary
storage.

## Licensing

SQLite3 Multiple Ciphers is MIT licensed. The amalgamation also carries
public-domain SQLite code, a password-hashing file under CC0-1.0, a block under
the Unlicense, and Argon2 under CC0-1.0 or Apache-2.0. The dependency is fetched
from crates.io at build time; its `LICENSE` and `SHA256SUMS` ship with the
`sqlite3mc-src` crate. KHEMNORA's own code in this crate is MIT.

## Verification

`tests/encryption.rs` proves that a keyed database has no plaintext SQLite
header, that the wrong key cannot read it, that the right key can, and that
`rekey` converts plaintext to encrypted and back. The C implementation's own
test suite belongs to the upstream project; KHEMNORA has not independently
audited its cryptography.
