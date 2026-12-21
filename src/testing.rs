//! Shared test helpers.
//!
//! One `TempDirectory` implementation for every unit and process-boundary
//! test, replacing the per-module hand-rolled copies. Directories are
//! created under the system temp dir with a process-unique name and removed
//! on drop; tests must never touch the real config or `dev_env/` trees.

use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static NEXT_TEMP_DIRECTORY_ID: AtomicU64 = AtomicU64::new(0);

/// A unique temporary directory that deletes itself when dropped.
#[derive(Debug)]
pub struct TempDirectory {
    path: PathBuf,
}

impl TempDirectory {
    pub fn new() -> Self {
        let temp_directory_id = NEXT_TEMP_DIRECTORY_ID.fetch_add(1, Ordering::Relaxed);
        let creation_time_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos() as u64;
        let path = std::env::temp_dir().join(format!(
            "osno2-test-{}-{temp_directory_id}-{creation_time_nanos}",
            std::process::id()
        ));
        fs::create_dir_all(&path).expect("create temporary test directory");
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Default for TempDirectory {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for TempDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
