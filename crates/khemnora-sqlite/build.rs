//! Compiles the SQLite3 Multiple Ciphers amalgamation into the static
//! `sqlite3` library that `libsqlite3-sys` links in this workspace.
//!
//! The flags mirror the important options of `libsqlite3-sys`'s own bundled
//! build so rusqlite behavior (FTS5, JSON, column metadata, foreign keys) stays
//! the same, with encryption compiled in. Temporary storage stays in memory so
//! plaintext can never spill to a temporary file.

fn main() {
    let source_dir = sqlite3mc_src::source_dir();
    let source = source_dir.join(sqlite3mc_src::SOURCE_FILE);

    let mut build = cc::Build::new();
    build
        .file(&source)
        .include(source_dir)
        .define("SQLITE_CORE", None)
        .define("SQLITE_THREADSAFE", "1")
        .define("SQLITE_DEFAULT_FOREIGN_KEYS", "1")
        .define("SQLITE_ENABLE_API_ARMOR", None)
        .define("SQLITE_ENABLE_COLUMN_METADATA", None)
        .define("SQLITE_ENABLE_DBSTAT_VTAB", None)
        .define("SQLITE_ENABLE_FTS3", None)
        .define("SQLITE_ENABLE_FTS3_PARENTHESIS", None)
        .define("SQLITE_ENABLE_FTS5", None)
        .define("SQLITE_ENABLE_JSON1", None)
        .define("SQLITE_ENABLE_MEMORY_MANAGEMENT", None)
        .define("SQLITE_ENABLE_RTREE", None)
        .define("SQLITE_ENABLE_STAT4", None)
        .define("SQLITE_SOUNDEX", None)
        .define("SQLITE_TEMP_STORE", "2")
        .define("SQLITE_USE_URI", None)
        .define("HAVE_USLEEP", "1")
        .define("HAVE_ISNAN", None)
        .warnings(false);

    // SQLite is compiled as one translation unit; GCC needs more stack.
    if build.get_compiler().is_like_gnu() {
        build.flag_if_supported("-Wno-discarded-qualifiers");
    }
    build.compile("sqlite3");

    println!("cargo:rerun-if-changed={}", source.display());
}
