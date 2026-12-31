//! Turns a pull request's GitHub timeline into Steward's events.
//!
//! The log keeps these events and not GitHub's responses, so an event that is
//! mapped wrong stays wrong. Reading the repository again gives GitHub's timeline as
//! it is then, not as it was.
//!
//! An event that is in neither [`Item`] nor [`IGNORED`] is an error, so that a kind
//! GitHub adds is noticed at the next sync.

use jiff::Timestamp;
use serde::de::{DeserializeOwned, Error as _, IgnoredAny};
use serde::{Deserialize, Deserializer};
use serde_json::Value;
use steward_core::model::{
    Actor, ActorType, Event, EventKind, IssueStateReason, ReviewState, SubjectType,
};

/// Timeline events that do not affect who a pull request waits for.
const IGNORED: &[&str] = &[
    "added_to_project",
    "added_to_project_v2",
    "added_to_stack",
    "auto_merge_disabled",
    "auto_merge_enabled",
    "auto_rebase_enabled",
    "auto_squash_enabled",
    "automatic_base_change_failed",
    "automatic_base_change_succeeded",
    "base_ref_changed",
    "base_ref_force_pushed",
    "comment_deleted",
    "connected",
    "convert_to_issue",
    "copilot_work_finished",
    "copilot_work_finished_failure",
    "copilot_work_started",
    "demilestoned",
    "deployed",
    "deployment_environment_changed",
    "disconnected",
    "head_ref_deleted",
    "head_ref_restored",
    "locked",
    "marked_as_duplicate",
    "mentioned",
    "milestoned",
    "moved_columns_in_project",
    "pinned",
    "project_v2_item_status_changed",
    "referenced",
    "removed_from_project",
    "removed_from_project_v2",
    "removed_from_stack",
    "subscribed",
    "transferred",
    "unlocked",
    "unmarked_as_duplicate",
    "unpinned",
    "unsubscribed",
    "user_blocked",
];

/// A pull request, as the list of a repository's pull requests gives it.
///
/// <https://docs.github.com/en/rest/pulls/pulls#list-pull-requests>
#[derive(Clone, Debug, Deserialize)]
pub struct PullRequest {
    pub number: u64,
    pub title: String,
    pub draft: Option<bool>,
    /// `None` for an account GitHub has deleted.
    pub user: Option<User>,
    pub created_at: Timestamp,
    pub closed_at: Option<Timestamp>,
    pub merged_at: Option<Timestamp>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct User {
    pub login: String,
    #[serde(rename = "type")]
    pub kind: ActorType,
}

impl From<User> for Actor {
    fn from(user: User) -> Self {
        Self {
            name: user.login,
            kind: user.kind,
        }
    }
}

/// The timeline events that Steward keeps, with the fields it reads.
///
/// <https://docs.github.com/en/rest/issues/timeline#list-timeline-events-for-an-issue>
#[derive(Deserialize)]
#[serde(tag = "event", rename_all = "snake_case")]
enum Item {
    Assigned(Assignment),
    Unassigned(Assignment),
    Closed {
        #[serde(flatten)]
        change: Change,
        #[serde(default, deserialize_with = "optional_upper_case")]
        state_reason: Option<IssueStateReason>,
    },
    Commented {
        node_id: String,
        user: Option<User>,
        created_at: Timestamp,
    },
    Committed {
        node_id: String,
        sha: String,
        committer: Committer,
    },
    ConvertToDraft(Change),
    #[serde(rename = "cross-referenced")]
    CrossReferenced {
        actor: Option<User>,
        created_at: Timestamp,
        source: Source,
    },
    HeadRefForcePushed(Change),
    Labeled(Labeling),
    Unlabeled(Labeling),
    Merged(Change),
    ReadyForReview(Change),
    Renamed {
        #[serde(flatten)]
        change: Change,
        rename: Rename,
    },
    Reopened(Change),
    ReviewDismissed {
        #[serde(flatten)]
        change: Change,
        dismissed_review: DismissedReview,
    },
    ReviewRequested(Request),
    ReviewRequestRemoved(Request),
    Reviewed {
        node_id: String,
        user: Option<User>,
        #[serde(deserialize_with = "upper_case")]
        state: ReviewState,
        /// Missing for a review that is still being drafted. GitHub shows one only
        /// to its author, so it is an error here.
        submitted_at: Timestamp,
    },
}

/// The fields that most events share.
#[derive(Deserialize)]
struct Change {
    node_id: String,
    actor: Option<User>,
    created_at: Timestamp,
}

#[derive(Deserialize)]
struct Assignment {
    #[serde(flatten)]
    change: Change,
    assignee: User,
}

#[derive(Deserialize)]
struct Labeling {
    #[serde(flatten)]
    change: Change,
    label: Label,
}

#[derive(Deserialize)]
struct Label {
    name: String,
}

#[derive(Deserialize)]
struct Request {
    #[serde(flatten)]
    change: Change,
    requested_reviewer: Option<User>,
    requested_team: Option<Team>,
}

#[derive(Deserialize)]
struct Team {
    slug: String,
}

#[derive(Deserialize)]
struct Committer {
    date: Timestamp,
}

#[derive(Deserialize)]
struct Rename {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct DismissedReview {
    #[serde(deserialize_with = "upper_case")]
    state: ReviewState,
    review_id: u64,
}

#[derive(Deserialize)]
struct Source {
    issue: SourceIssue,
}

/// An issue or a pull request. GitHub sends `pull_request` only for the second.
#[derive(Deserialize)]
struct SourceIssue {
    number: u64,
    pull_request: Option<IgnoredAny>,
}

/// Reads a name that GitHub sends in lower case and Steward stores in upper case.
fn upper_case<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    deserializer: D,
) -> Result<T, D::Error> {
    let name = String::deserialize(deserializer)?.to_uppercase();
    serde_json::from_value(Value::String(name)).map_err(D::Error::custom)
}

fn optional_upper_case<'de, D: Deserializer<'de>, T: DeserializeOwned>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    Option::<String>::deserialize(deserializer)?
        .map(|name| serde_json::from_value(Value::String(name.to_uppercase())))
        .transpose()
        .map_err(D::Error::custom)
}

/// A timeline that cannot be stored without losing or inventing a fact.
#[derive(Debug, thiserror::Error)]
pub enum NormalizeError {
    #[error("cannot read the {event:?} event {node_id} on #{number}: {source}")]
    Item {
        number: u64,
        event: String,
        /// Empty if GitHub sent no id.
        node_id: String,
        source: serde_json::Error,
    },
    #[error("#{number} has no draft flag and no draft events")]
    NoDraftFlag { number: u64 },
}

/// The events Steward keeps from a pull request's timeline, and the ones GitHub
/// leaves out of it, oldest first.
///
/// `Opened` can come after a commit, because a commit's date can be earlier than the
/// pull request.
///
/// # Errors
///
/// If the timeline has an event that Steward does not know, or one without a field
/// that Steward reads, or if the pull request has no draft flag and no draft events.
pub fn events(pull: &PullRequest, timeline: Vec<Value>) -> Result<Vec<Event>, NormalizeError> {
    let mut events = Vec::with_capacity(timeline.len() + 1);
    for item in timeline {
        let text = |field: &str| item[field].as_str().unwrap_or_default().to_owned();
        let name = text("event");
        if IGNORED.contains(&name.as_str()) {
            continue;
        }
        let node_id = text("node_id");
        let item = Item::deserialize(item).map_err(|source| NormalizeError::Item {
            number: pull.number,
            event: name,
            node_id,
            source,
        })?;
        events.push(event(pull.number, item));
    }

    let opened = opened(pull, &events)?;
    events.push(opened);
    events.extend(unreported_ending(pull, &events));
    events.sort_by_key(|event| {
        let opens = matches!(event.kind, EventKind::Opened { .. });
        (event.occurred_at, !opens)
    });
    Ok(events)
}

fn event(number: u64, item: Item) -> Event {
    let (change, kind) = match item {
        Item::Assigned(Assignment { change, assignee }) => {
            (change, EventKind::Assigned(assignee.into()))
        }
        Item::Unassigned(Assignment { change, assignee }) => {
            (change, EventKind::Unassigned(assignee.into()))
        }
        Item::Closed {
            change,
            state_reason,
        } => (change, EventKind::Closed(state_reason)),
        Item::Commented {
            node_id,
            user: actor,
            created_at,
        } => (
            Change {
                node_id,
                actor,
                created_at,
            },
            EventKind::Comment,
        ),
        Item::Committed {
            node_id,
            sha,
            committer,
        } => (
            Change {
                node_id,
                // GitHub names the commit's author, who is not always the account
                // that pushed it to this branch.
                actor: None,
                created_at: committer.date,
            },
            EventKind::Commit { oid: sha },
        ),
        Item::ConvertToDraft(change) => (change, EventKind::ConvertToDraft),
        Item::CrossReferenced {
            actor,
            created_at,
            source: Source { issue },
        } => {
            let source_type = match issue.pull_request {
                Some(_) => SubjectType::PullRequest,
                None => SubjectType::Issue,
            };
            let source_number = issue.number;
            let node_id = cross_reference_id(number, source_type, source_number, created_at);
            (
                Change {
                    node_id,
                    actor,
                    created_at,
                },
                EventKind::CrossReferenced {
                    source_type,
                    source_number,
                },
            )
        }
        Item::HeadRefForcePushed(change) => (change, EventKind::ForcePushed),
        Item::Labeled(Labeling { change, label }) => {
            (change, EventKind::Labeled { name: label.name })
        }
        Item::Unlabeled(Labeling { change, label }) => {
            (change, EventKind::Unlabeled { name: label.name })
        }
        Item::Merged(change) => (change, EventKind::Merged),
        Item::ReadyForReview(change) => (change, EventKind::ReadyForReview),
        Item::Renamed {
            change,
            rename: Rename { from, to },
        } => (
            change,
            EventKind::Renamed {
                before: from,
                after: to,
            },
        ),
        Item::Reopened(change) => (change, EventKind::Reopened),
        Item::ReviewDismissed {
            change,
            dismissed_review,
        } => (
            change,
            EventKind::ReviewDismissed {
                previous_state: dismissed_review.state,
                review_id: dismissed_review.review_id.to_string(),
            },
        ),
        Item::ReviewRequested(Request {
            change,
            requested_reviewer,
            requested_team,
        }) => {
            let asked = asked(requested_reviewer, requested_team);
            (change, EventKind::ReviewRequested(asked))
        }
        Item::ReviewRequestRemoved(Request {
            change,
            requested_reviewer,
            requested_team,
        }) => {
            let asked = asked(requested_reviewer, requested_team);
            (change, EventKind::ReviewRequestRemoved(asked))
        }
        Item::Reviewed {
            node_id,
            user: actor,
            state,
            submitted_at: created_at,
        } => (
            Change {
                node_id,
                actor,
                created_at,
            },
            EventKind::Review(state),
        ),
    };
    Event {
        subject_type: SubjectType::PullRequest,
        subject_number: number,
        kind,
        occurred_at: change.created_at,
        source_id: change.node_id,
        actor: change.actor.map(Actor::from),
    }
}

/// The user or team a review was requested from. GitHub sometimes names neither.
fn asked(user: Option<User>, team: Option<Team>) -> Option<Actor> {
    user.map(Actor::from).or_else(|| {
        team.map(|team| Actor {
            name: team.slug,
            kind: ActorType::Team,
        })
    })
}

/// The `source_id` of a `CrossReferenced` event on pull request `number`.
///
/// GitHub gives the event no id. This one is built from the event's own fields and not
/// from its position, so a second sync builds the same one.
pub(super) fn cross_reference_id(
    number: u64,
    source_type: SubjectType,
    source_number: u64,
    at: Timestamp,
) -> String {
    let name = match source_type {
        SubjectType::PullRequest => "pull_request",
        SubjectType::Issue => "issue",
    };
    format!("xref:{number}:{name}:{source_number}:{}", key_time(at))
}

/// The `source_id` of a pull request's `Opened` event.
pub(super) fn opened_id(number: u64) -> String {
    format!("pr:{number}:opened")
}

/// A time as it is written in a `source_id`.
///
/// The offset is `+00:00` and not `Z`, because the logs that exist have it. A
/// different spelling would add a second copy of every event keyed by its time.
fn key_time(at: Timestamp) -> impl std::fmt::Display {
    at.strftime("%Y-%m-%dT%H:%M:%S+00:00")
}

/// The opening, which GitHub has no event for.
fn opened(pull: &PullRequest, events: &[Event]) -> Result<Event, NormalizeError> {
    // Every change between draft and ready leaves an event, so the first one says
    // what the pull request was before it. With no such event it never changed, so
    // the current flag is the opening one.
    let draft = events
        .iter()
        .find_map(|event| match event.kind {
            EventKind::ReadyForReview => Some(true),
            EventKind::ConvertToDraft => Some(false),
            _ => None,
        })
        .or(pull.draft)
        .ok_or(NormalizeError::NoDraftFlag {
            number: pull.number,
        })?;
    // `pull.title` is the current title. The first rename has the title before it.
    let title = events
        .iter()
        .find_map(|event| match &event.kind {
            EventKind::Renamed { before, .. } => Some(before),
            _ => None,
        })
        .unwrap_or(&pull.title);
    Ok(Event {
        subject_type: SubjectType::PullRequest,
        subject_number: pull.number,
        kind: EventKind::Opened {
            title: title.clone(),
            draft,
        },
        occurred_at: pull.created_at,
        source_id: opened_id(pull.number),
        actor: pull.user.clone().map(Actor::from),
    })
}

/// The close or merge that is missing from a timeline.
///
/// GitHub can close a pull request without putting a `closed` event in its timeline.
/// The pull request's `closed_at` still has the time.
fn unreported_ending(pull: &PullRequest, events: &[Event]) -> Option<Event> {
    let closed_at = pull.closed_at?;
    // A reopening before `closed_at` belongs to an earlier close.
    let reported = events.iter().any(|event| {
        event.occurred_at >= closed_at
            && matches!(
                event.kind,
                EventKind::Closed(_) | EventKind::Merged | EventKind::Reopened
            )
    });
    if reported {
        return None;
    }
    let kind = if pull.merged_at.is_some() {
        EventKind::Merged
    } else {
        EventKind::Closed(None)
    };
    Some(Event {
        subject_type: SubjectType::PullRequest,
        subject_number: pull.number,
        occurred_at: closed_at,
        // The time is in the key because a pull request can close more than once.
        source_id: format!("pr:{}:{}:{}", pull.number, kind.name(), key_time(closed_at)),
        kind,
        // The list of pull requests does not say who closed one.
        actor: None,
    })
}
