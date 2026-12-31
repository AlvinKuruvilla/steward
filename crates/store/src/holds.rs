//! Holds, and the tags and reactions that can lift them.

use std::collections::BTreeMap;

use rusqlite::Row;
use steward_core::holds::{Condition, Hold, Reaction, Tag, Tagged, Version};

use crate::{Error, RepositoryId, Store, timestamp};

fn condition(row: &Row<'_>) -> rusqlite::Result<Condition> {
    if let Some(number) = row.get("until_pull")? {
        return Ok(Condition::PullClosed(number));
    }
    if let Some(login) = row.get("until_reply_from")? {
        return Ok(Condition::Replied(login));
    }
    Ok(Condition::Tagged(Tagged {
        package: row.get("until_package")?,
        version: Version {
            major: row.get("until_major")?,
            minor: row.get("until_minor")?,
            patch: row.get("until_patch")?,
        },
    }))
}

impl Store {
    /// Every hold in the repository by pull request number, lifted ones included.
    ///
    /// # Errors
    ///
    /// If the query fails.
    pub fn holds(&self, repository: RepositoryId) -> Result<BTreeMap<u64, Hold>, Error> {
        let holds = self
            .conn
            .prepare(
                "SELECT subject_number, until_package, until_major, until_minor, \
                        until_patch, until_pull, until_reply_from, placed_at \
                 FROM holds WHERE repo_id = ?1",
            )?
            .query_map([repository.0], |row| {
                let hold = Hold {
                    until: condition(row)?,
                    placed_at: timestamp(row, "placed_at")?,
                };
                Ok((row.get("subject_number")?, hold))
            })?
            .collect::<Result<_, _>>()?;
        Ok(holds)
    }

    /// Holds a pull request from now on, in place of any hold already on it.
    ///
    /// # Errors
    ///
    /// If the write fails. The schema refuses a hold that waits for its own pull
    /// request.
    pub fn place_hold(
        &self,
        repository: RepositoryId,
        number: u64,
        until: &Condition,
    ) -> Result<(), Error> {
        let (mut tagged, mut pull, mut login) = (None, None, None);
        match until {
            Condition::Tagged(until) => tagged = Some(until),
            Condition::PullClosed(other) => pull = Some(other),
            Condition::Replied(from) => login = Some(from),
        }
        // `REPLACE` deletes the old row first, so `placed_at` takes its default
        // again, which dates a changed hold from the change.
        self.conn.execute(
            "INSERT OR REPLACE INTO holds ( \
                 repo_id, subject_number, until_package, until_major, until_minor, \
                 until_patch, until_pull, until_reply_from \
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            (
                repository.0,
                number,
                tagged.and_then(|until| until.package.as_ref()),
                tagged.map(|until| until.version.major),
                tagged.map(|until| until.version.minor),
                tagged.map(|until| until.version.patch),
                pull,
                login,
            ),
        )?;
        Ok(())
    }

    /// Removes a pull request's hold, if it has one.
    ///
    /// # Errors
    ///
    /// If the write fails.
    pub fn clear_hold(&self, repository: RepositoryId, number: u64) -> Result<(), Error> {
        self.conn.execute(
            "DELETE FROM holds WHERE repo_id = ?1 AND subject_number = ?2",
            (repository.0, number),
        )?;
        Ok(())
    }

    /// The repository's tags as of its last sync, by name.
    ///
    /// # Errors
    ///
    /// If the query fails.
    pub fn tags(&self, repository: RepositoryId) -> Result<Vec<Tag>, Error> {
        let tags = self
            .conn
            .prepare("SELECT name, dated_at FROM tags WHERE repo_id = ?1 ORDER BY name")?
            .query_map([repository.0], |row| {
                Ok(Tag {
                    name: row.get("name")?,
                    dated_at: timestamp(row, "dated_at")?,
                })
            })?
            .collect::<Result<_, _>>()?;
        Ok(tags)
    }

    /// Replaces the repository's tags.
    ///
    /// # Errors
    ///
    /// If a write fails, in which case the old tags stay.
    pub fn replace_tags(&mut self, repository: RepositoryId, tags: &[Tag]) -> Result<(), Error> {
        let transaction = self.conn.transaction()?;
        transaction.execute("DELETE FROM tags WHERE repo_id = ?1", [repository.0])?;
        for tag in tags {
            transaction
                .prepare_cached("INSERT INTO tags (repo_id, name, dated_at) VALUES (?1, ?2, ?3)")?
                .execute((repository.0, &tag.name, tag.dated_at.to_string()))?;
        }
        transaction.commit()?;
        Ok(())
    }

    /// Every stored reaction in the repository, by pull request number.
    ///
    /// # Errors
    ///
    /// If the query fails.
    pub fn reactions(
        &self,
        repository: RepositoryId,
    ) -> Result<BTreeMap<u64, Vec<Reaction>>, Error> {
        let rows: Vec<(u64, Reaction)> = self
            .conn
            .prepare(
                "SELECT subject_number, node_id, login, content, reacted_at \
                 FROM reactions WHERE repo_id = ?1 ORDER BY subject_number, rowid",
            )?
            .query_map([repository.0], |row| {
                let reaction = Reaction {
                    node_id: row.get("node_id")?,
                    login: row.get("login")?,
                    content: row.get("content")?,
                    at: timestamp(row, "reacted_at")?,
                };
                Ok((row.get("subject_number")?, reaction))
            })?
            .collect::<Result<_, _>>()?;
        let mut by_number: BTreeMap<u64, Vec<Reaction>> = BTreeMap::new();
        for (number, reaction) in rows {
            by_number.entry(number).or_default().push(reaction);
        }
        Ok(by_number)
    }

    /// Replaces the repository's reactions, given by pull request number.
    ///
    /// # Errors
    ///
    /// If a write fails, in which case the old reactions stay.
    pub fn replace_reactions(
        &mut self,
        repository: RepositoryId,
        by_number: &BTreeMap<u64, Vec<Reaction>>,
    ) -> Result<(), Error> {
        let transaction = self.conn.transaction()?;
        transaction.execute("DELETE FROM reactions WHERE repo_id = ?1", [repository.0])?;
        for (number, reactions) in by_number {
            for reaction in reactions {
                transaction
                    .prepare_cached(
                        "INSERT INTO reactions ( \
                             node_id, repo_id, subject_number, login, content, reacted_at \
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    )?
                    .execute((
                        &reaction.node_id,
                        repository.0,
                        number,
                        &reaction.login,
                        &reaction.content,
                        reaction.at.to_string(),
                    ))?;
            }
        }
        transaction.commit()?;
        Ok(())
    }
}
