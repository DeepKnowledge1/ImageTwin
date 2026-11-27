use crate::visual::Signature;
use rusqlite::{params, Connection, OptionalExtension, Result};
use std::path::Path;

pub(crate) struct Cache(Connection);

impl Cache {
    pub(crate) fn open(path: &Path) -> Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(std::time::Duration::from_secs(2))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE IF NOT EXISTS visual_v1 (
                 path TEXT PRIMARY KEY, stamp TEXT NOT NULL,
                 phash INTEGER NOT NULL, dhash INTEGER NOT NULL,
                 width INTEGER NOT NULL, height INTEGER NOT NULL, rgb BLOB NOT NULL
             );",
        )?;
        Ok(Self(connection))
    }

    pub(crate) fn get(&self, path: &Path, stamp: &str) -> Option<Signature> {
        let path = path.to_str()?;
        self.0
            .prepare_cached(
                "SELECT phash,dhash,width,height,rgb FROM visual_v1 WHERE path=?1 AND stamp=?2",
            )
            .ok()?
            .query_row(params![path, stamp], |row| {
                let phash = row.get::<_, i64>(0)? as u64;
                let dhash = row.get::<_, i64>(1)? as u64;
                let width = row.get(2)?;
                let height = row.get(3)?;
                let rgb: Vec<u8> = row.get(4)?;
                Ok(rgb.try_into().ok().map(|rgb| Signature {
                    phash,
                    dhash,
                    width,
                    height,
                    rgb,
                }))
            })
            .optional()
            .ok()
            .flatten()
            .flatten()
    }

    pub(crate) fn remove(
        &mut self,
        paths: &std::collections::HashSet<std::path::PathBuf>,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut visual = tx.prepare_cached("DELETE FROM visual_v1 WHERE path=?1")?;
            for path in paths.iter().filter_map(|path| path.to_str()) {
                visual.execute([path])?;
            }
        }
        tx.commit()
    }

    pub(crate) fn store(
        &mut self,
        entries: impl IntoIterator<Item = (impl AsRef<Path>, String, Signature)>,
    ) -> Result<()> {
        let transaction = self.0.transaction()?;
        {
            let mut statement = transaction
                .prepare_cached("INSERT OR REPLACE INTO visual_v1 VALUES (?1,?2,?3,?4,?5,?6,?7)")?;
            for (path, stamp, signature) in entries {
                if let Some(path) = path.as_ref().to_str() {
                    statement.execute(params![
                        path,
                        stamp,
                        signature.phash as i64,
                        signature.dhash as i64,
                        signature.width,
                        signature.height,
                        &signature.rgb[..]
                    ])?;
                }
            }
        }
        transaction.commit()
    }
}
