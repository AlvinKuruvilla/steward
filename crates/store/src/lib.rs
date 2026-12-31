//! Steward's SQLite database.
//!
//! The crate has no HTTP client. Its connection cannot open a second database file.
//! Both keep a language model's output away from the event log
//! (`docs/design/0001-llm-boundary.md`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::Connection;
use rusqlite::ffi::SQLITE_ATTACH;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};

mod migrate;

/// How long a write waits for another writer before it fails with "database is
/// locked".
///
/// Arbitrary. It has to outlast one pull request's batch of inserts. A longer wait
/// would leave the window hanging if a writer is stuck. Reads never wait, because
/// the write-ahead log lets them run beside a writer.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot create the directory {path}: {source}")]
    CreateDirectory { path: PathBuf, source: io::Error },

    #[error("cannot open {path}: {source}")]
    Open {
        path: PathBuf,
        source: rusqlite::Error,
    },

    #[error("cannot apply migration {name}: {source}")]
    Migration {
        name: &'static str,
        source: rusqlite::Error,
    },

    #[error(
        "migration {name} has changed since it was applied to this database. \
         Restore the file, and put the change in a new migration"
    )]
    EditedMigration { name: &'static str },

    #[error(
        "the database has migration {version}, which this version of Steward does \
         not. Install the version that wrote it, or a later one"
    )]
    UnknownMigration { version: u32 },

    #[error("the database refused a query: {0}")]
    Query(#[from] rusqlite::Error),
}

/// A connection to a database whose schema is up to date.
#[derive(Debug)]
pub struct Store {
    #[cfg_attr(not(test), expect(dead_code, reason = "no query is written yet"))]
    conn: Connection,
}

impl Store {
    /// Opens the database at `path` and applies the migrations it lacks.
    ///
    /// Creates the file and its directory if they do not exist.
    ///
    /// # Errors
    ///
    /// If the directory or file cannot be created or opened, if the database has a
    /// migration this version of Steward lacks or one edited since it was applied, or
    /// if a migration or query fails.
    ///
    /// If two processes create the same database at once, one can fail with
    /// "database is locked", because SQLite does not wait for a lock while it turns
    /// on the write-ahead log. Opening again succeeds.
    pub fn open(path: &Path) -> Result<Self, Error> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory).map_err(|source| Error::CreateDirectory {
                path: directory.to_owned(),
                source,
            })?;
        }
        let mut conn = connect(path).map_err(|source| Error::Open {
            path: path.to_owned(),
            source,
        })?;
        migrate::apply(&mut conn, migrate::MIGRATIONS)?;
        Ok(Self { conn })
    }
}

fn connect(path: &Path) -> rusqlite::Result<Connection> {
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(BUSY_TIMEOUT)?;
    conn.pragma_update(None, "foreign_keys", true)?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    // `ATTACH` is denied because it is how a query on this connection would reach
    // the file that enrichment is to live in. rusqlite reports an `ATTACH` as
    // `Unknown`, not `Attach`, when the file name is a parameter or an expression,
    // because SQLite then does not pass the name on.
    conn.authorizer(Some(|context: AuthContext<'_>| match context.action {
        AuthAction::Attach { .. }
        | AuthAction::Unknown {
            code: SQLITE_ATTACH,
            ..
        } => Authorization::Deny,
        _ => Authorization::Allow,
    }))?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_open_creates_the_directory_and_the_schema() {
        let home = tempfile::tempdir().expect("a directory");
        let path = home.path().join("dev.steward.app/steward.db");
        let store = Store::open(&path).expect("a new database");
        let tables: Vec<String> = store
            .conn
            .prepare(
                "SELECT name FROM sqlite_schema \
                 WHERE type = 'table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
            )
            .and_then(|mut query| query.query_map([], |row| row.get(0))?.collect())
            .expect("the tables");
        assert_eq!(
            tables,
            [
                "events",
                "holds",
                "maintainers",
                "reactions",
                "repositories",
                "schema_migrations",
                "tags",
            ]
        );
    }

    #[test]
    fn foreign_keys_and_the_write_ahead_log_are_on() {
        let home = tempfile::tempdir().expect("a directory");
        let store = Store::open(&home.path().join("steward.db")).expect("a new database");
        let foreign_keys: bool = store
            .conn
            .pragma_query_value(None, "foreign_keys", |row| row.get(0))
            .expect("a setting");
        let journal_mode: String = store
            .conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .expect("a setting");
        assert!(foreign_keys);
        assert_eq!(journal_mode, "wal");
    }

    #[test]
    fn a_second_database_file_is_refused() {
        let home = tempfile::tempdir().expect("a directory");
        let store = Store::open(&home.path().join("steward.db")).expect("a new database");
        let other = home.path().join("enrichment.db");
        let other_name = other.to_str().expect("a UTF-8 path");
        for refused in [
            store
                .conn
                .execute(&format!("ATTACH '{other_name}' AS enrichment"), []),
            store
                .conn
                .execute(&format!("ATTACH '{other_name}' || '' AS enrichment"), []),
            store.conn.execute("ATTACH ?1 AS enrichment", [other_name]),
        ] {
            let refused = refused.expect_err("should be refused").to_string();
            assert!(refused.contains("not authorized"), "{refused}");
        }
        assert!(!other.exists());
    }
}
