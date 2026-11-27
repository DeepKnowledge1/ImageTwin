use crate::visual::Signature;
use rusqlite::{params, Connection, OptionalExtension, Result};
use std::{fs::Metadata, path::Path};

pub(crate) fn stamp(metadata: &Metadata) -> Option<String> {
    use std::time::UNIX_EPOCH;
    let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let created = metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
    Some(format!("{}:{modified:?}:{created:?}", metadata.len()))
}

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
             );
             CREATE TABLE IF NOT EXISTS dimensions_v1 (
                 path TEXT PRIMARY KEY, stamp TEXT NOT NULL,
                 width INTEGER NOT NULL, height INTEGER NOT NULL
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

    pub(crate) fn dimensions(&self, path: &Path, stamp: &str) -> Option<(u32, u32)> {
        self.0
            .prepare_cached(
                "SELECT width,height FROM dimensions_v1 WHERE path=?1 AND stamp=?2
             UNION ALL SELECT width,height FROM visual_v1 WHERE path=?1 AND stamp=?2 LIMIT 1",
            )
            .ok()?
            .query_row(params![path.to_str()?, stamp], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })
            .ok()
    }

    pub(crate) fn store_dimensions(
        &mut self,
        entries: &[(std::path::PathBuf, String, (u32, u32))],
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut statement =
                tx.prepare_cached("INSERT OR REPLACE INTO dimensions_v1 VALUES (?1,?2,?3,?4)")?;
            for (path, stamp, (width, height)) in entries {
                if let Some(path) = path.to_str() {
                    statement.execute(params![path, stamp, width, height])?;
                }
            }
        }
        tx.commit()
    }

    pub(crate) fn remove(
        &mut self,
        paths: &std::collections::HashSet<std::path::PathBuf>,
    ) -> Result<()> {
        let tx = self.0.transaction()?;
        {
            let mut visual = tx.prepare_cached("DELETE FROM visual_v1 WHERE path=?1")?;
            let mut dimensions = tx.prepare_cached("DELETE FROM dimensions_v1 WHERE path=?1")?;
            for path in paths.iter().filter_map(|path| path.to_str()) {
                visual.execute([path])?;
                dimensions.execute([path])?;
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
