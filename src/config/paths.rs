//! Platform-correct osno2 directory resolution.
//!
//! `AppPaths::resolve` is pure computation: it reads platform directories
//! (and two explicit env overrides) and creates nothing. Creating the
//! directories is a separate, explicit step (`ensure_directories_exist`)
//! performed once by the session launcher, so merely asking for a path —
//! as every IPC client does on startup — has no filesystem side effects.
//!
//! Overrides: set `OSNO2_CONFIG_DIR` and/or `OSNO2_IPC_RUNTIME_DIR` to
//! redirect those trees (e.g. to a `dev_env/` sandbox during development).
//! There is deliberately no build-profile-based switching: a debug binary
//! installed on a user's machine behaves exactly like a release binary.

use std::{
    env,
    io::{self, ErrorKind},
    path::{Path, PathBuf},
};

use directories::{ProjectDirs, UserDirs};

/// Environment variable overriding the config directory.
pub const CONFIG_DIR_ENV_OVERRIDE: &str = "OSNO2_CONFIG_DIR";
/// Environment variable overriding the IPC runtime directory.
pub const IPC_RUNTIME_DIR_ENV_OVERRIDE: &str = "OSNO2_IPC_RUNTIME_DIR";

#[derive(Debug)]
pub struct AppPaths {
    config_dir: PathBuf,
    library_dir: PathBuf,
    playlists_dir: PathBuf,
    ipc_runtime_dir: PathBuf,
    music_root_dir: PathBuf,
}

impl AppPaths {
    /// Resolves all osno2 paths without touching the filesystem.
    pub fn resolve() -> io::Result<Self> {
        let config_dir = Self::resolve_config_dir()?;
        let ipc_runtime_dir = Self::resolve_ipc_runtime_dir()?;
        Ok(Self {
            library_dir: config_dir.join("library"),
            playlists_dir: config_dir.join("playlists"),
            config_dir,
            ipc_runtime_dir,
            music_root_dir: Self::resolve_music_root(),
        })
    }

    /// Creates the directories this session needs. Called explicitly,
    /// once, by the launcher before it spawns services or seeds config;
    /// never from `resolve`.
    pub fn ensure_directories_exist(&self) -> io::Result<()> {
        for directory in [
            &self.config_dir,
            &self.library_dir,
            &self.playlists_dir,
            &self.ipc_runtime_dir,
        ] {
            std::fs::create_dir_all(directory).map_err(|error| {
                io::Error::new(
                    error.kind(),
                    format!(
                        "failed to create osno2 directory {}: {error}",
                        directory.display()
                    ),
                )
            })?;
        }
        Ok(())
    }

    fn resolve_config_dir() -> io::Result<PathBuf> {
        if let Some(override_path) = env::var_os(CONFIG_DIR_ENV_OVERRIDE) {
            return Ok(PathBuf::from(override_path));
        }
        ProjectDirs::from("", "", "osno2")
            .map(|project_dirs| project_dirs.config_dir().to_path_buf())
            .ok_or_else(|| {
                io::Error::new(
                    ErrorKind::NotFound,
                    "failed to resolve the platform config directory",
                )
            })
    }

    fn resolve_ipc_runtime_dir() -> io::Result<PathBuf> {
        if let Some(override_path) = env::var_os(IPC_RUNTIME_DIR_ENV_OVERRIDE) {
            return Ok(PathBuf::from(override_path));
        }
        ProjectDirs::from("", "", "osno2")
            .map(|project_dirs| project_dirs.data_local_dir().join("ipc"))
            .ok_or_else(|| {
                io::Error::new(
                    ErrorKind::NotFound,
                    "failed to resolve the platform IPC runtime directory",
                )
            })
    }

    fn resolve_music_root() -> PathBuf {
        UserDirs::new()
            .and_then(|user_dirs| user_dirs.audio_dir().map(Path::to_path_buf))
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn config_dir(&self) -> &Path {
        &self.config_dir
    }

    pub fn library_dir(&self) -> &Path {
        &self.library_dir
    }

    pub fn playlists_dir(&self) -> &Path {
        &self.playlists_dir
    }

    pub fn ipc_runtime_dir(&self) -> &Path {
        &self.ipc_runtime_dir
    }

    pub fn music_root(&self) -> &Path {
        &self.music_root_dir
    }

    pub fn wezterm_config(&self) -> PathBuf {
        self.config_dir.join("wezterm-osno2.lua")
    }

    /// File identifying (and, on Unix, locking) the single active session.
    pub fn session_lock_file(&self) -> PathBuf {
        self.config_dir.join("session.lock")
    }

    pub fn app_config_file(&self) -> PathBuf {
        self.config_dir.join("config.toml")
    }

    pub fn index_db(&self) -> PathBuf {
        self.library_dir.join("index.db")
    }

    pub fn tracks_toml_file(&self) -> PathBuf {
        self.library_dir.join("tracks.toml")
    }
}
