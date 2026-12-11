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

/// A directory under the system temp dir, removed when dropped.
pub struct ScratchDir(std::path::PathBuf);

impl ScratchDir {
    pub fn new(prefix: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    pub fn join(&self, name: &str) -> std::path::PathBuf {
        self.0.join(name)
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A file from `dev/ssh`, the dev SSH server's throwaway keys.
pub fn dev_ssh_file(name: &str) -> String {
    format!("{}/../dev/ssh/{name}", env!("CARGO_MANIFEST_DIR"))
}
