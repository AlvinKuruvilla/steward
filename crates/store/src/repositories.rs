//! The repositories Steward has started to sync, and who maintains each.

use std::collections::BTreeSet;

use jiff::Timestamp;
use rusqlite::{OptionalExtension, Row, named_params};

use crate::{Error, Store, optional_timestamp};

/// The id of a repository's row in the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepositoryId(pub(crate) i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub id: RepositoryId,
    pub owner: String,
    pub name: String,
    /// When a sync last finished, or `None` if none has.
    pub last_sync: Option<Timestamp>,
}

impl Repository {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: RepositoryId(row.get("id")?),
            owner: row.get("owner")?,
            name: row.get("name")?,
            last_sync: optional_timestamp(row, "last_sync")?,
        })
    }
}

impl Store {
    /// Every repository, by owner and then name.
    ///
    /// # Errors
    ///
    /// If the query fails.
    pub fn repositories(&self) -> Result<Vec<Repository>, Error> {
        let repositories = self
            .conn
            .prepare("SELECT id, owner, name, last_sync FROM repositories ORDER BY owner, name")?
            .query_map([], Repository::read)?
            .collect::<Result<_, _>>()?;
        Ok(repositories)
    }

    /// One repository, or `None` if no sync of it has started.
    ///
    /// # Errors
    ///
    /// If the query fails.
    pub fn repository(&self, owner: &str, name: &str) -> Result<Option<Repository>, Error> {
        let repository = self
            .conn
            .query_row(
                "SELECT id, owner, name, last_sync FROM repositories \
                 WHERE owner = ?1 AND name = ?2",
                (owner, name),
                Repository::read,
            )
            .optional()?;
        Ok(repository)
    }

    /// Adds a repository, or updates its node id if it is already there.
    ///
    /// # Errors
    ///
    /// If the write fails.
    pub fn add_repository(
        &self,
        owner: &str,
        name: &str,
        node_id: &str,
    ) -> Result<RepositoryId, Error> {
        let id = self.conn.query_row(
            "INSERT INTO repositories (owner, name, node_id) VALUES (?1, ?2, ?3) \
             ON CONFLICT (owner, name) DO UPDATE SET node_id = excluded.node_id \
             RETURNING id",
            (owner, name, node_id),
            |row| row.get(0),
        )?;
        Ok(RepositoryId(id))
    }

    /// Records that a sync of the repository has just finished.
    ///
    /// # Errors
    ///
    /// If the write fails.
    pub fn record_sync(&self, repository: RepositoryId) -> Result<(), Error> {
        self.conn.execute(
            "UPDATE repositories SET last_sync = strftime('%Y-%m-%dT%H:%M:%SZ', 'now') \
             WHERE id = ?1",
            [repository.0],
        )?;
        Ok(())
    }

    /// The logins of the repository's maintainers as of its last sync, or `None` if no
    /// sync has read the list or the last one could not.
    ///
    /// # Errors
    ///
    /// If the query fails.
    pub fn maintainers(&self, repository: RepositoryId) -> Result<Option<BTreeSet<String>>, Error> {
        // One statement reads both whether there is a list and who is on it, so a
        // sync cannot replace the list between the two reads. The join gives a
        // repository with an empty list one row, whose login is `NULL`.
        let rows: Vec<Option<String>> = self
            .conn
            .prepare(
                "SELECT m.login FROM repositories r \
                 LEFT JOIN maintainers m ON m.repo_id = r.id \
                 WHERE r.id = ?1 AND r.maintainers_read_at IS NOT NULL",
            )?
            .query_map([repository.0], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        Ok((!rows.is_empty()).then(|| rows.into_iter().flatten().collect()))
    }

    /// Replaces the repository's maintainers. `None` records that the list could
    /// not be read.
    ///
    /// # Errors
    ///
    /// If a write fails, in which case the old list stays.
    pub fn replace_maintainers(
        &mut self,
        repository: RepositoryId,
        logins: Option<&BTreeSet<String>>,
    ) -> Result<(), Error> {
        let transaction = self.conn.transaction()?;
        transaction.execute("DELETE FROM maintainers WHERE repo_id = ?1", [repository.0])?;
        for login in logins.into_iter().flatten() {
            transaction
                .prepare_cached("INSERT INTO maintainers (repo_id, login) VALUES (?1, ?2)")?
                .execute((repository.0, login))?;
        }
        transaction.execute(
            "UPDATE repositories SET maintainers_read_at = \
             CASE WHEN :read THEN strftime('%Y-%m-%dT%H:%M:%SZ', 'now') END \
             WHERE id = :id",
            named_params! {":read": logins.is_some(), ":id": repository.0},
        )?;
        transaction.commit()?;
        Ok(())
    }
}
