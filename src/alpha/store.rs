use std::path::Path;

use redb::{Database, ReadableDatabase, TableDefinition};
use thiserror::Error;

use super::state::SessionState;

const SESSION_TABLE: TableDefinition<&str, &[u8]> = TableDefinition::new("alpha_session");
const LAST_TRACK_KEY: &str = "last_track";

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("database error: {0}")]
    Database(#[from] redb::DatabaseError),
    #[error("transaction error: {0}")]
    Transaction(#[from] redb::TransactionError),
    #[error("table error: {0}")]
    Table(#[from] redb::TableError),
    #[error("storage error: {0}")]
    Storage(#[from] redb::StorageError),
    #[error("commit error: {0}")]
    Commit(#[from] redb::CommitError),
    #[error("saved last-track value is invalid: {0}")]
    Serialization(#[from] serde_json::Error),
}

/// The Model-owned persistence boundary for the alpha session state.
pub struct SessionStore {
    db: Database,
}

impl SessionStore {
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        let db = Database::create(path)?;
        let write_txn = db.begin_write()?;
        {
            write_txn.open_table(SESSION_TABLE)?;
        }
        write_txn.commit()?;
        Ok(Self { db })
    }

    pub fn load_last_track(&self) -> Result<Option<String>, StoreError> {
        let read_txn = self.db.begin_read()?;
        let table = read_txn.open_table(SESSION_TABLE)?;
        let Some(value) = table.get(LAST_TRACK_KEY)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(value.value())?))
    }

    pub fn save_last_track(&self, path: &str) -> Result<(), StoreError> {
        let encoded = serde_json::to_vec(path)?;
        let write_txn = self.db.begin_write()?;
        {
            let mut table = write_txn.open_table(SESSION_TABLE)?;
            table.insert(LAST_TRACK_KEY, encoded.as_slice())?;
        }
        write_txn.commit()?;
        Ok(())
    }

    pub fn restore_session(&self) -> Result<SessionState, StoreError> {
        Ok(SessionState::restore(self.load_last_track()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alpha::state::{PlaybackIntent, PlaybackStatus};
    use std::{
        fs,
        path::PathBuf,
        time::{SystemTime, UNIX_EPOCH},
    };

    struct TempDirectory(PathBuf);

    impl TempDirectory {
        fn new() -> Self {
            let nonce = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("osno2-alpha-store-{}-{nonce}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for TempDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn last_track_survives_store_recreation_and_restores_paused() {
        let temp_dir = TempDirectory::new();
        let db_path = temp_dir.0.join("session.redb");
        let path = r"C:\Music\Björk\夜の 歌.flac";

        {
            let store = SessionStore::open(&db_path).unwrap();
            store.save_last_track(path).unwrap();
        }

        let reopened = SessionStore::open(&db_path).unwrap();
        let restored = reopened.restore_session().unwrap();
        assert_eq!(restored.selected_track(), Some(path));
        assert_eq!(restored.playback_status(), PlaybackStatus::Paused);
        assert_eq!(restored.playback_intent(), PlaybackIntent::Pause);
    }

    #[test]
    fn empty_store_restores_without_a_selected_track() {
        let temp_dir = TempDirectory::new();
        let store = SessionStore::open(&temp_dir.0.join("session.redb")).unwrap();

        let restored = store.restore_session().unwrap();
        assert_eq!(restored.selected_track(), None);
        assert_eq!(restored.playback_status(), PlaybackStatus::Stopped);
    }
}
