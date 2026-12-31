//! Steward's SQLite database.
//!
//! The crate has no HTTP client. Its connection cannot open a second database file.
//! Both keep a language model's output away from the event log
//! (`docs/design/0001-llm-boundary.md`).

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use jiff::Timestamp;
use rusqlite::Connection;
use rusqlite::ffi::SQLITE_ATTACH;
use rusqlite::hooks::{AuthAction, AuthContext, Authorization};
use rusqlite::types::Type;
use rusqlite::{Row, RowIndex};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

mod events;
mod holds;
mod migrate;
mod repositories;

pub use events::Written;
pub use repositories::{Repository, RepositoryId};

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

    #[error("cannot read event {source_id}: {source}")]
    Event {
        source_id: String,
        source: Box<dyn std::error::Error + Send + Sync>,
    },

    #[error("the database refused a query: {0}")]
    Query(#[from] rusqlite::Error),
}

/// A connection to a database whose schema is up to date.
#[derive(Debug)]
pub struct Store {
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

    /// Runs several reads on the database as it is at the first of them.
    ///
    /// Without it, a sync could write between two reads. A write inside `read` is
    /// undone, because the transaction is never committed.
    ///
    /// # Errors
    ///
    /// If `read` fails, or the transaction cannot start.
    pub fn snapshot<T, E: From<Error>>(
        &self,
        read: impl FnOnce(&Self) -> Result<T, E>,
    ) -> Result<T, E> {
        let _transaction = self.conn.unchecked_transaction().map_err(Error::from)?;
        read(self)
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

// Times are stored as text such as `2026-09-23T14:05:00Z`, which is how
// `Timestamp` writes a whole second.

fn timestamp(row: &Row<'_>, column: &str) -> rusqlite::Result<Timestamp> {
    parse_timestamp(row, column, &row.get::<_, String>(column)?)
}

fn optional_timestamp(row: &Row<'_>, column: &str) -> rusqlite::Result<Option<Timestamp>> {
    row.get::<_, Option<String>>(column)?
        .map(|text| parse_timestamp(row, column, &text))
        .transpose()
}

fn parse_timestamp(row: &Row<'_>, column: &str, text: &str) -> rusqlite::Result<Timestamp> {
    let index = column.idx(row.as_ref())?;
    text.parse()
        .map_err(|err| rusqlite::Error::FromSqlConversionFailure(index, Type::Text, Box::new(err)))
}

/// The name that serde gives a variant without fields.
fn text(variant: &impl Serialize) -> String {
    match serde_json::to_value(variant) {
        Ok(Value::String(name)) => name,
        other => unreachable!("a variant without fields is a string, got {other:?}"),
    }
}

fn from_text<T: DeserializeOwned>(name: String) -> serde_json::Result<T> {
    serde_json::from_value(Value::String(name))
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
