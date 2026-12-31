//! What each screen shows, worked out from the database and the rules.
//!
//! The types serialize to the shapes in `web/src/api.ts`.

use std::collections::{BTreeMap, BTreeSet};

use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use steward_core::holds::{self, Condition, Evidence, Hold, Reaction, Tag, parse_tag};
use steward_core::model::Event;
use steward_core::policy::Policy;
use steward_core::state::{
    BlockedOn, Derivation, WorkflowState, current, fold, last_reply, summarise,
};
use steward_store::{RepositoryId, Store};

use crate::sync::Progress;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{owner}/{name} has no events; sync it first")]
    NotSynced { owner: String, name: String },
    #[error("no events for {owner}/{name}#{number}")]
    NoPullRequest {
        owner: String,
        name: String,
        number: u64,
    },
    #[error("#{number} is already {how}")]
    AlreadyFinished {
        number: u64,
        /// `merged` or `closed`.
        how: String,
    },
    #[error("{tag} is already tagged, at or above {wanted}")]
    AlreadyTagged { tag: String, wanted: String },
    #[error("'{0}' is not a version. Write it as 0.6.0 or name-0.6.0")]
    NotAVersion(String),
    #[error("no tag here is named like '{wanted}'. Tag prefixes: {prefixes}")]
    UnknownPrefix { wanted: String, prefixes: String },
    #[error("#{0} cannot wait for itself")]
    WaitsForItself(u64),
    #[error("no pull request #{0} has been read. Read again if it is new")]
    UnknownPullRequest(u64),
    #[error("'{0}' has not taken part in any pull request here")]
    UnknownPerson(String),
    #[error(transparent)]
    Store(#[from] steward_store::Error),
}

/// A repository in the list of them.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Repository {
    pub owner: String,
    pub name: String,
    pub last_sync: Option<Timestamp>,
    pub syncing: bool,
    pub pull_requests_read: usize,
    pub sync_error: Option<String>,
}

/// Where a pull request is, what put it there, and what it is about.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Standing {
    pub number: u64,
    pub title: Option<String>,
    pub state: WorkflowState,
    pub blocked_on: BlockedOn,
    pub derivation: Derivation,
    pub since: Timestamp,
    pub author: Option<String>,
    pub author_is_bot: bool,
    pub labels: Vec<String>,
    pub comments: usize,
    pub last_kind: Option<&'static str>,
    pub last_actor: Option<String>,
    pub last_at: Option<Timestamp>,
    /// If false, a missing `reply` does not mean that no maintainer has replied.
    pub maintainers_known: bool,
    pub reply: Option<LastReply>,
    pub hold: Option<Held>,
}

/// A maintainer's latest comment or review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct LastReply {
    pub by: String,
    pub at: Timestamp,
    pub author_active_at: Option<Timestamp>,
}

/// What a hold waits for, as the interface writes it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Until {
    /// A version being tagged: `0.6.0`, or `tokio-util-0.7.21` with a package.
    Version { version: String },
    /// Another pull request being merged or closed.
    Pull { number: u64 },
    /// A comment, review or reaction from one person.
    Reply { login: String },
}

/// What a pull request is held for, and what lifted the hold if it has lifted.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Held {
    pub until: Until,
    pub placed_at: Timestamp,
    /// `None` while the hold stands.
    pub lifted_at: Option<Timestamp>,
    /// The tag's name; `MERGED` or `CLOSED`; `comment` or `review`; or GitHub's name
    /// for a reaction, such as `THUMBS_UP`.
    pub lifted_by: Option<String>,
}

/// A pull request's own page: where it stands, how it got there, and the evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct PullRequest {
    pub standing: Standing,
    pub episodes: Vec<Episode>,
    pub events: Vec<Moment>,
}

/// One stretch of a pull request's life, in one state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Episode {
    pub start: Timestamp,
    /// `None` for the last one, even if the pull request is finished.
    pub end: Option<Timestamp>,
    pub state: WorkflowState,
    pub blocked_on: BlockedOn,
    pub derivation: Derivation,
}

/// One event, as evidence.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Moment {
    /// The event's `source_id`.
    pub id: String,
    pub kind: &'static str,
    pub occurred_at: Timestamp,
    pub actor: Option<String>,
    pub actor_is_bot: bool,
    /// False for every actor if the repository has no maintainer list.
    pub actor_is_maintainer: bool,
    pub payload: Map<String, Value>,
}

/// Every repository that has been synced, and every one a sync was started for.
///
/// # Errors
///
/// If the database cannot be read.
pub fn repositories(store: &Store, syncs: Vec<Progress>) -> Result<Vec<Repository>, Error> {
    let mut rows: BTreeMap<(String, String), Repository> = store
        .repositories()?
        .into_iter()
        .map(|known| {
            let row = Repository {
                owner: known.owner.clone(),
                name: known.name.clone(),
                last_sync: known.last_sync,
                syncing: false,
                pull_requests_read: 0,
                sync_error: None,
            };
            ((known.owner, known.name), row)
        })
        .collect();
    for sync in syncs {
        let key = (sync.owner.clone(), sync.name.clone());
        // A repository has no row in the database until its first sync has reached
        // GitHub.
        let last_sync = rows.get(&key).and_then(|known| known.last_sync);
        rows.insert(
            key,
            Repository {
                last_sync,
                ..sync.into()
            },
        );
    }
    Ok(rows.into_values().collect())
}

impl From<Progress> for Repository {
    fn from(sync: Progress) -> Self {
        Self {
            syncing: sync.running(),
            owner: sync.owner,
            name: sync.name,
            last_sync: None,
            pull_requests_read: sync.pull_requests,
            sync_error: sync.error,
        }
    }
}

/// Which pull requests [`queue`] lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Which {
    Open,
    All,
}

/// Every pull request's standing. The one that has been in its state longest is first,
/// because it is the likeliest to have been forgotten.
///
/// # Errors
///
/// If the repository has no events, or the database cannot be read.
pub fn queue(
    store: &Store,
    rules: &Policy,
    owner: &str,
    name: &str,
    which: Which,
) -> Result<Vec<Standing>, Error> {
    let not_synced = || Error::NotSynced {
        owner: owner.to_owned(),
        name: name.to_owned(),
    };
    let (known, holds) = store.snapshot(|store| {
        let id = repository(store, owner, name)?.ok_or_else(not_synced)?;
        Ok::<_, Error>((
            Known::read(store, id, store.pull_requests(id)?)?,
            store.holds(id)?,
        ))
    })?;
    if known.pulls.is_empty() {
        return Err(not_synced());
    }
    let mut standings: Vec<Standing> = known
        .pulls
        .keys()
        .filter_map(|&number| known.standing(number, rules, holds.get(&number)))
        .filter(|standing| which == Which::All || !standing.state.is_finished())
        .collect();
    standings.sort_by_key(|standing| standing.since);
    Ok(standings)
}

/// One pull request: its standing, every episode, and every event.
///
/// # Errors
///
/// If the pull request has no events, or the database cannot be read.
pub fn pull_request(
    store: &Store,
    rules: &Policy,
    owner: &str,
    name: &str,
    number: u64,
) -> Result<PullRequest, Error> {
    let missing = || no_pull_request(owner, name, number);
    let (known, hold) = store.snapshot(|store| {
        let id = repository(store, owner, name)?.ok_or_else(missing)?;
        let hold = store.holds(id)?.remove(&number);
        let mut pulls = BTreeMap::from([(number, store.pull_request(id, number)?)]);
        // Whether this hold has lifted depends on the other pull request.
        if let Some(Hold {
            until: Condition::PullClosed(other),
            ..
        }) = hold
        {
            pulls.insert(other, store.pull_request(id, other)?);
        }
        Ok::<_, Error>((Known::read(store, id, pulls)?, hold))
    })?;
    let standing = known
        .standing(number, rules, hold.as_ref())
        .ok_or_else(missing)?;

    let events = &known.pulls[&number];
    let maintainers = known.maintainers.as_ref();
    let mut ordered: Vec<&Event> = events.iter().collect();
    ordered.sort_by_key(|event| event.occurred_at);
    Ok(PullRequest {
        standing,
        episodes: fold(events, rules, maintainers)
            .into_iter()
            .map(|interval| Episode {
                start: interval.start,
                end: interval.end,
                state: interval.standing.state,
                blocked_on: interval.standing.blocked_on,
                derivation: interval.standing.derivation,
            })
            .collect(),
        events: ordered
            .into_iter()
            .map(|event| Moment {
                id: event.source_id.clone(),
                kind: event.kind.name(),
                occurred_at: event.occurred_at,
                actor: actor(event),
                actor_is_bot: event
                    .actor
                    .as_ref()
                    .is_some_and(|actor| rules.is_bot(actor)),
                actor_is_maintainer: event.actor.as_ref().is_some_and(|actor| {
                    maintainers.is_some_and(|logins| logins.contains(&actor.name))
                }),
                payload: event.kind.payload(),
            })
            .collect(),
    })
}

/// Holds a pull request, in place of any hold already on it.
///
/// # Errors
///
/// If the pull request is finished or has no events, or if `until` is already met, has a
/// version that does not parse, or names the held pull request itself.
///
/// If `until` names a pull request or a person that the database does not have, or a tag
/// prefix that no version tag has. A misspelled one would hold the pull request until the
/// hold was removed. Any prefix is accepted while no version is tagged.
///
/// If the database cannot be read or written.
pub fn place_hold(
    store: &Store,
    owner: &str,
    name: &str,
    number: u64,
    until: &Until,
) -> Result<Held, Error> {
    let missing = || no_pull_request(owner, name, number);
    let (id, known) = store.snapshot(|store| {
        let id = repository(store, owner, name)?.ok_or_else(missing)?;
        Ok::<_, Error>((id, Known::read(store, id, store.pull_requests(id)?)?))
    })?;
    let events = known.pulls.get(&number).ok_or_else(missing)?;
    // Neither the rules nor the maintainers affect whether it is finished.
    let now = current(events, &Policy::default(), None).ok_or_else(missing)?;
    if now.standing.state.is_finished() {
        return Err(Error::AlreadyFinished {
            number,
            how: finished(now.standing.state).to_lowercase(),
        });
    }

    let until = known.condition(until, number)?;
    let hold = Hold {
        until: until.clone(),
        placed_at: Timestamp::now(),
    };
    // A reply counts only if it comes after the hold, so none can lift it yet.
    if let Some(by) = known.held(number, &hold).lifted_by {
        match &until {
            Condition::Tagged(wanted) => {
                return Err(Error::AlreadyTagged {
                    tag: by,
                    wanted: wanted.to_string(),
                });
            }
            Condition::PullClosed(other) => {
                return Err(Error::AlreadyFinished {
                    number: *other,
                    how: by.to_lowercase(),
                });
            }
            Condition::Replied(_) => {}
        }
    }

    store.place_hold(id, number, &until)?;
    let placed = store.holds(id)?.remove(&number).ok_or_else(missing)?;
    Ok(known.held(number, &placed))
}

/// Removes a pull request's hold, lifted or not. Removing none is not an error.
///
/// # Errors
///
/// If the database cannot be written.
pub fn clear_hold(store: &Store, owner: &str, name: &str, number: u64) -> Result<(), Error> {
    if let Some(id) = repository(store, owner, name)? {
        store.clear_hold(id, number)?;
    }
    Ok(())
}

fn repository(store: &Store, owner: &str, name: &str) -> Result<Option<RepositoryId>, Error> {
    Ok(store.repository(owner, name)?.map(|known| known.id))
}

fn no_pull_request(owner: &str, name: &str, number: u64) -> Error {
    Error::NoPullRequest {
        owner: owner.to_owned(),
        name: name.to_owned(),
        number,
    }
}

/// What the database has about a repository.
struct Known {
    /// The events of the pull requests that were read, by number.
    pulls: BTreeMap<u64, Vec<Event>>,
    maintainers: Option<BTreeSet<String>>,
    tags: Vec<Tag>,
    reactions: BTreeMap<u64, Vec<Reaction>>,
}

impl Known {
    fn read(
        store: &Store,
        id: RepositoryId,
        pulls: BTreeMap<u64, Vec<Event>>,
    ) -> Result<Self, Error> {
        Ok(Self {
            pulls,
            maintainers: store.maintainers(id)?,
            tags: store.tags(id)?,
            reactions: store.reactions(id)?,
        })
    }

    /// `None` if the pull request has no events.
    fn standing(&self, number: u64, rules: &Policy, hold: Option<&Hold>) -> Option<Standing> {
        let events = self.pulls.get(&number)?;
        let now = current(events, rules, self.maintainers.as_ref())?;
        let about = summarise(events, rules);
        let nobody = BTreeSet::new();
        let reply = last_reply(events, self.maintainers.as_ref().unwrap_or(&nobody));
        Some(Standing {
            number,
            title: about.title.map(str::to_owned),
            state: now.standing.state,
            blocked_on: now.standing.blocked_on,
            derivation: now.standing.derivation,
            since: now.start,
            author: about.author.map(|author| author.name.clone()),
            author_is_bot: about.author_is_bot,
            labels: about.labels.into_iter().map(str::to_owned).collect(),
            comments: about.comments,
            last_kind: about.last.map(|event| event.kind.name()),
            last_actor: about.last.and_then(actor),
            last_at: about.last.map(|event| event.occurred_at),
            maintainers_known: self.maintainers.is_some(),
            reply: reply.map(|reply| LastReply {
                by: reply.by.to_owned(),
                at: reply.at,
                author_active_at: reply.author_active_at,
            }),
            hold: hold.map(|hold| self.held(number, hold)),
        })
    }

    fn held(&self, number: u64, hold: &Hold) -> Held {
        let reactions = self.reactions.get(&number).map_or(&[][..], Vec::as_slice);
        let lifted = holds::lifted(number, hold, &self.pulls, &self.tags, reactions);
        Held {
            until: match &hold.until {
                Condition::Tagged(tagged) => Until::Version {
                    version: tagged.to_string(),
                },
                Condition::PullClosed(other) => Until::Pull { number: *other },
                Condition::Replied(login) => Until::Reply {
                    login: login.clone(),
                },
            },
            placed_at: hold.placed_at,
            lifted_at: lifted.as_ref().map(|lifted| lifted.at),
            lifted_by: lifted.map(|lifted| match lifted.by {
                Evidence::Tag(tag) => tag.name.clone(),
                Evidence::Pull(state) => finished(state).to_owned(),
                Evidence::Reply(event) => event.kind.name().to_owned(),
                Evidence::Reaction(reaction) => reaction.content.clone(),
            }),
        }
    }

    /// The condition that `until` asks for, checked against what the database has.
    fn condition(&self, until: &Until, number: u64) -> Result<Condition, Error> {
        match until {
            Until::Version { version } => {
                let wanted =
                    parse_tag(version).ok_or_else(|| Error::NotAVersion(version.clone()))?;
                let packages: BTreeSet<Option<String>> = self
                    .tags
                    .iter()
                    .filter_map(|tag| Some(parse_tag(&tag.name)?.package))
                    .collect();
                // With no version tagged yet, there is no prefix to check against.
                if !packages.is_empty() && !packages.contains(&wanted.package) {
                    let mut prefixes: Vec<String> = packages
                        .into_iter()
                        .map(|package| package.unwrap_or_else(|| "no prefix".to_owned()))
                        .collect();
                    prefixes.sort();
                    return Err(Error::UnknownPrefix {
                        wanted: version.clone(),
                        prefixes: prefixes.join(", "),
                    });
                }
                Ok(Condition::Tagged(wanted))
            }
            Until::Pull { number: other } if *other == number => Err(Error::WaitsForItself(number)),
            Until::Pull { number: other } if self.pulls.contains_key(other) => {
                Ok(Condition::PullClosed(*other))
            }
            Until::Pull { number: other } => Err(Error::UnknownPullRequest(*other)),
            Until::Reply { login } => {
                let actors = self
                    .pulls
                    .values()
                    .flatten()
                    .filter_map(|event| Some(&event.actor.as_ref()?.name));
                // Stored as GitHub spells it, which can differ in case.
                actors
                    .chain(self.maintainers.iter().flatten())
                    .find(|person| person.to_lowercase() == login.to_lowercase())
                    .map(|person| Condition::Replied(person.clone()))
                    .ok_or_else(|| Error::UnknownPerson(login.clone()))
            }
        }
    }
}

/// `MERGED` or `CLOSED`: how a finished pull request ended, as the interface names it.
fn finished(state: WorkflowState) -> &'static str {
    if state == WorkflowState::Merged {
        "MERGED"
    } else {
        "CLOSED"
    }
}

fn actor(event: &Event) -> Option<String> {
    event.actor.as_ref().map(|actor| actor.name.clone())
}
