//! Shared by the tests that need the seeded dev database.

/// What a test calls when it can't reach the dev database.
///
/// Locally that skips the test (it returns early after this), so `cargo test`
/// stays usable without a database. With `WATERFOWL_REQUIRE_DEV_DB` set, as CI
/// sets it, it fails instead: a green run there must mean the database tests
/// actually ran.
pub fn dev_database_unreachable(error: impl std::fmt::Display) {
    if std::env::var_os("WATERFOWL_REQUIRE_DEV_DB").is_some() {
        panic!("dev database unreachable and WATERFOWL_REQUIRE_DEV_DB is set: {error}");
    }
    eprintln!("skipping: dev database unreachable ({error})");
}
