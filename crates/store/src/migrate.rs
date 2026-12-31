//! Applies the schema's migrations, forward only.
//!
//! The database records each one it has applied in `schema_migrations`, with a
//! checksum of its SQL. The Python backend reads and writes the same records, so this
//! crate and the Python backend can each open a database the other has migrated.

use rusqlite::{Connection, TransactionBehavior};
use sha2::{Digest, Sha256};

use crate::Error;

pub(crate) struct Migration {
    version: u32,
    name: &'static str,
    /// Must not contain `BEGIN` or `COMMIT`, because it runs in a transaction.
    sql: &'static str,
}

/// Every migration, in the order they are applied.
pub(crate) const MIGRATIONS: &[Migration] = &[
    Migration {
        version: 1,
        name: "events",
        sql: include_str!("../../../src/steward/migrations/0001_events.sql"),
    },
    Migration {
        version: 2,
        name: "maintainers",
        sql: include_str!("../../../src/steward/migrations/0002_maintainers.sql"),
    },
    Migration {
        version: 3,
        name: "holds",
        sql: include_str!("../../../src/steward/migrations/0003_holds.sql"),
    },
];

const LEDGER: &str = "
CREATE TABLE IF NOT EXISTS schema_migrations (
    version    INTEGER PRIMARY KEY,
    name       TEXT    NOT NULL,
    checksum   TEXT    NOT NULL,
    applied_at TEXT    NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
        CHECK (applied_at IS strftime('%Y-%m-%dT%H:%M:%SZ', applied_at))
) STRICT
";

impl Migration {
    /// SHA-256 of the SQL, in lower-case hexadecimal.
    fn checksum(&self) -> String {
        Sha256::digest(self.sql)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }
}

/// Applies the migrations the database lacks, all of them or none.
pub(crate) fn apply(conn: &mut Connection, migrations: &[Migration]) -> Result<(), Error> {
    conn.execute_batch(LEDGER)?;
    if pending(conn, migrations)?.is_empty() {
        return Ok(());
    }
    // `Immediate` takes the write lock before the second look at what is pending.
    // With a deferred transaction, two processes that open a database together after
    // an update could both find the new migration pending. The slower one's write
    // would then fail with "database is locked".
    let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for migration in pending(&transaction, migrations)? {
        transaction
            .execute_batch(migration.sql)
            .map_err(|source| Error::Migration {
                name: migration.name,
                source,
            })?;
        transaction.execute(
            "INSERT INTO schema_migrations (version, name, checksum) VALUES (?1, ?2, ?3)",
            (migration.version, migration.name, migration.checksum()),
        )?;
    }
    transaction.commit()?;
    Ok(())
}

fn pending<'a>(
    conn: &Connection,
    migrations: &'a [Migration],
) -> Result<Vec<&'a Migration>, Error> {
    let applied: Vec<(u32, String)> = conn
        .prepare("SELECT version, checksum FROM schema_migrations ORDER BY version")?
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (version, checksum) in &applied {
        let migration = migrations
            .iter()
            .find(|migration| migration.version == *version)
            .ok_or(Error::UnknownMigration { version: *version })?;
        if migration.checksum() != *checksum {
            return Err(Error::EditedMigration {
                name: migration.name,
            });
        }
    }
    Ok(migrations
        .iter()
        .filter(|migration| {
            applied
                .iter()
                .all(|(version, _)| *version != migration.version)
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::fs;
    use std::path::Path;
    use std::sync::Barrier;
    use std::thread;

    use super::*;
    use crate::Store;

    #[test]
    fn every_migration_file_is_listed() {
        let directory = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../src/steward/migrations");
        let files: BTreeSet<String> = fs::read_dir(directory)
            .expect("the migrations")
            .map(|entry| {
                let name = entry.expect("a file").file_name();
                name.into_string().expect("a UTF-8 name")
            })
            .filter(|name| name.ends_with(".sql"))
            .collect();
        let listed = MIGRATIONS
            .iter()
            .map(|migration| format!("{:04}_{}.sql", migration.version, migration.name))
            .collect();
        assert_eq!(files, listed);
        assert!(MIGRATIONS.is_sorted_by_key(|migration| migration.version));
    }

    #[test]
    fn the_checksums_are_the_ones_python_recorded() {
        // From the `schema_migrations` of a database that Python migrated. If one
        // changes, no existing database opens.
        let recorded = [
            "cc7eb059b51f3f93acdbe062bd4ce7794a44ef7d1aac5a520db451d135b50608",
            "3085072fddeb4845d45cdfbe000578dc94c6a065b3d04b3ad36464c993462f00",
            "897dde6b10e5fa57c42696bb1360b235a5b337df20256a98a58aced25232f61c",
        ];
        let checksums: Vec<String> = MIGRATIONS.iter().map(Migration::checksum).collect();
        assert_eq!(checksums[..recorded.len()], recorded);
    }

    fn applied(conn: &Connection) -> i64 {
        conn.query_row("SELECT count(*) FROM schema_migrations", [], |row| {
            row.get(0)
        })
        .expect("a count")
    }

    #[test]
    fn a_failed_migration_leaves_nothing_behind() {
        let mut conn = Connection::open_in_memory().expect("a database");
        let migrations = [
            Migration {
                version: 1,
                name: "whole",
                sql: "CREATE TABLE whole (id INTEGER);",
            },
            Migration {
                version: 2,
                name: "broken",
                sql: "CREATE TABLE half (id INTEGER); INSERT INTO missing VALUES (1);",
            },
        ];
        let failed = apply(&mut conn, &migrations).expect_err("should fail");
        assert!(
            matches!(failed, Error::Migration { name: "broken", .. }),
            "{failed}"
        );
        assert_eq!(applied(&conn), 0);
        assert!(!conn.table_exists(None, "whole").expect("an answer"));
        assert!(!conn.table_exists(None, "half").expect("an answer"));
    }

    #[test]
    fn an_edited_migration_is_refused() {
        let mut conn = Connection::open_in_memory().expect("a database");
        apply(&mut conn, MIGRATIONS).expect("the schema");
        conn.execute(
            "UPDATE schema_migrations SET checksum = 'x' WHERE version = 2",
            [],
        )
        .expect("an update");
        let refused = apply(&mut conn, MIGRATIONS).expect_err("should be refused");
        assert!(
            matches!(
                refused,
                Error::EditedMigration {
                    name: "maintainers"
                }
            ),
            "{refused}"
        );
    }

    #[test]
    fn a_migration_this_version_lacks_is_refused() {
        let mut conn = Connection::open_in_memory().expect("a database");
        apply(&mut conn, MIGRATIONS).expect("the schema");
        let older = &MIGRATIONS[..MIGRATIONS.len() - 1];
        let refused = apply(&mut conn, older).expect_err("should be refused");
        assert!(
            matches!(refused, Error::UnknownMigration { version: 3.. }),
            "{refused}"
        );
    }

    #[test]
    fn opening_a_database_from_several_threads_migrates_it_once() {
        let home = tempfile::tempdir().expect("a directory");
        let path = home.path().join("steward.db");
        // A database that an older version left, already using the write-ahead log.
        let mut older = crate::connect(&path).expect("a database");
        apply(&mut older, &MIGRATIONS[..1]).expect("the first migration");
        let start = Barrier::new(8);
        thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    start.wait();
                    Store::open(&path).expect("a database");
                });
            }
        });
        let conn = Connection::open(&path).expect("the database");
        let expected = i64::try_from(MIGRATIONS.len()).expect("a small number");
        assert_eq!(applied(&conn), expected);
    }
}
