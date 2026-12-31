//! Copies a repository's history from GitHub into the database.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use futures_util::TryStreamExt;
use jiff::Timestamp;
use steward_core::holds::Condition;
use steward_core::policy::Policy;
use steward_core::state::current;
use steward_store::{Store, Written};

use crate::github::{self, GitHub};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    GitHub(#[from] github::Error),
    #[error(transparent)]
    Store(#[from] steward_store::Error),
}

/// Reads a repository's history into the database, start to finish.
///
/// `written` is called after each pull request is stored.
///
/// # Errors
///
/// If a read from GitHub, or a read or write of the database, fails. The pull requests
/// written before that stay, and the next sync skips the events it already has.
pub async fn run(
    github: &GitHub,
    store: &mut Store,
    owner: &str,
    name: &str,
    mut written: impl FnMut(Written),
) -> Result<(), Error> {
    let repository = github.repository(owner, name).await?;
    let id = store.add_repository(owner, name, &repository.node_id)?;

    let mut pull_requests = pin!(github.events(owner, name));
    while let Some(events) = pull_requests.try_next().await? {
        written(store.write_events(id, &events)?);
    }

    let maintainers = if repository.can_push {
        Some(github.maintainers(owner, name).await?)
    } else {
        None
    };
    store.replace_maintainers(id, maintainers.as_ref())?;
    store.replace_tags(id, &github.tags(owner, name).await?)?;

    let mut reactions = BTreeMap::new();
    for (number, hold) in store.holds(id)? {
        // Neither the policy nor the maintainers affect whether it is finished.
        let now = current(&store.pull_request(id, number)?, &Policy::default(), None);
        if now.is_some_and(|now| now.standing.state.is_finished()) {
            store.clear_hold(id, number)?;
        } else if matches!(hold.until, Condition::Replied(_)) {
            reactions.insert(number, github.reactions(owner, name, number).await?);
        }
    }
    store.replace_reactions(id, &reactions)?;
    store.record_sync(id)?;
    Ok(())
}

/// How far a sync has got.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Progress {
    pub owner: String,
    pub name: String,
    pub started_at: Timestamp,
    pub pull_requests: usize,
    /// How many events were not in the database before.
    pub new: usize,
    pub existing: usize,
    /// `None` while the sync runs.
    pub finished_at: Option<Timestamp>,
    pub error: Option<String>,
}

impl Progress {
    #[must_use]
    pub fn running(&self) -> bool {
        self.finished_at.is_none()
    }
}

type ByRepository = BTreeMap<(String, String), Progress>;

/// Each repository's last sync since the app started. A clone shares them.
#[derive(Clone, Debug, Default)]
pub struct Syncs(Arc<Mutex<ByRepository>>);

impl Syncs {
    /// Starts a sync in the background, unless the repository already has one running.
    ///
    /// Returns the progress of the sync that is now running. Must be called inside a
    /// Tokio runtime.
    pub fn start(&self, github: GitHub, database: PathBuf, owner: &str, name: &str) -> Progress {
        let key = (owner.to_owned(), name.to_owned());
        let started = Progress {
            owner: owner.to_owned(),
            name: name.to_owned(),
            started_at: Timestamp::now(),
            pull_requests: 0,
            new: 0,
            existing: 0,
            finished_at: None,
            error: None,
        };
        {
            let mut syncs = self.lock();
            if let Some(running) = syncs.get(&key).filter(|sync| sync.running()) {
                return running.clone();
            }
            syncs.insert(key.clone(), started.clone());
        }

        let syncs = self.clone();
        tokio::spawn(async move {
            // The sync is a task of its own, so that a panic in it is reported as an
            // error. A sync left as running could not be started again.
            let sync = tokio::spawn({
                let (syncs, key) = (syncs.clone(), key.clone());
                async move {
                    let mut store = Store::open(&database)?;
                    let (owner, name) = &key;
                    run(&github, &mut store, owner, name, |written| {
                        syncs.update(&key, |progress| {
                            progress.pull_requests += 1;
                            progress.new += written.new;
                            progress.existing += written.existing;
                        });
                    })
                    .await
                }
            });
            let error = match sync.await {
                Ok(outcome) => outcome.err().map(|error: Error| error.to_string()),
                Err(stopped) => Some(format!("the sync stopped: {stopped}")),
            };
            syncs.update(&key, |progress| {
                progress.error = error;
                progress.finished_at = Some(Timestamp::now());
            });
        });
        started
    }

    /// The repository's last sync, running or not.
    #[must_use]
    pub fn get(&self, owner: &str, name: &str) -> Option<Progress> {
        let key = (owner.to_owned(), name.to_owned());
        self.lock().get(&key).cloned()
    }

    /// The last sync of each repository.
    #[must_use]
    pub fn all(&self) -> Vec<Progress> {
        self.lock().values().cloned().collect()
    }

    fn update(&self, key: &(String, String), change: impl FnOnce(&mut Progress)) {
        if let Some(progress) = self.lock().get_mut(key) {
            change(progress);
        }
    }

    fn lock(&self) -> MutexGuard<'_, ByRepository> {
        // Nothing done under the lock can leave a `Progress` half changed, so a thread
        // that panicked while holding it does no harm.
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
