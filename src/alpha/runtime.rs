//! iceoryx2 node construction in osno2's per-user IPC runtime directory.
//!
//! Every osno2 process builds its node identically (same root, same
//! `osno2_` prefix), which is what lets independently spawned processes
//! discover each other's services by name.

use std::{error::Error, fs, io};

use iceoryx2::{
    config::Config,
    prelude::{FileName, Node, NodeBuilder, Path as IpcPath, ipc},
};

use crate::config::paths::AppPaths;

/// Creates an IPC node in osno2's per-user runtime directory.
/// All osno2 processes use the same root and prefix to join the same services.
pub fn create_node() -> Result<Node<ipc::Service>, Box<dyn Error>> {
    let paths = AppPaths::resolve()?;
    let runtime_dir = paths.ipc_runtime_dir();
    fs::create_dir_all(runtime_dir)?;

    let runtime_path = runtime_dir.to_str().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "osno2 IPC runtime path is not valid UTF-8",
        )
    })?;
    let runtime_path = IpcPath::try_from(runtime_path)?;

    let mut config = Config::default();
    // Disable dead-node cleanup on node creation/destruction. Every
    // ephemeral CLI/UI client node would otherwise race the long-lived
    // Model/Playback nodes' cleanup: iceoryx2 0.10.1 can then panic with
    // "Unable to acquire monitor cleaner since the Node is still alive"
    // when a just-created sibling node looks dead mid-startup. Dead
    // service attachments are still reaped by service-open cleanup
    // (cleanup_dead_nodes_on_open, left enabled), and the launcher
    // clears the whole runtime directory when a new session starts.
    config.global.node.cleanup_dead_nodes_on_creation = false;
    config.global.node.cleanup_dead_nodes_on_destruction = false;
    config.global.set_root_path(&runtime_path);
    config.global.prefix = FileName::try_from("osno2_")?;

    Ok(NodeBuilder::new()
        .config(&config)
        .create::<ipc::Service>()?)
}

#[cfg(test)]
mod tests {
    use super::IpcPath;
    use crate::config::paths::AppPaths;

    #[test]
    fn app_ipc_directory_is_accepted_by_iceoryx2_path_type() {
        let paths = AppPaths::resolve().expect("resolve platform paths");
        let runtime_dir = paths.ipc_runtime_dir();
        let path = runtime_dir.to_str().expect("IPC path should be UTF-8");

        assert!(IpcPath::try_from(path).is_ok(), "invalid IPC path: {path}");
    }
}
