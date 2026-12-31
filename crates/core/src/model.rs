//! The event log's types, and the JSON its payloads are stored as.

use alloc::string::{String, ToString};

use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// The state of a review: the button the reviewer picked when submitting it,
/// `Pending` before that, or `Dismissed` afterwards.
///
/// GitHub sends these in lower case on a timeline and in upper case from the
/// reviews endpoint. Steward stores upper case.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum ReviewState {
    /// A review still being drafted. GitHub shows one only to its author, so the
    /// log never holds one.
    Pending,
    /// Neither an approval nor a request for changes, so it creates no
    /// obligation.
    Commented,
    Approved,
    ChangesRequested,
    /// GitHub overwrites a review's state with this when it is dismissed.
    /// [`EventKind::ReviewDismissed`] has the state it held before.
    Dismissed,
}

/// The kind of account that acted, or that an event names.
///
/// All but `Team` are the `type` GitHub's REST API gives a user.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ActorType {
    User,
    Bot,
    Organization,
    /// A placeholder for an account that a repository import could not match.
    Mannequin,
    /// A review can be requested from a team.
    Team,
}

/// Why an issue is in the state it is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum IssueStateReason {
    Completed,
    NotPlanned,
    Duplicate,
    Reopened,
}

/// What an event happened to.
///
/// The stored names are the ones the `subject_type` column accepts, in
/// `crates/store/migrations/0001_events.sql`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectType {
    PullRequest,
    Issue,
}

/// A user, bot or team.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Actor {
    /// A login, or a team's slug. A team has no login.
    pub name: String,
    #[serde(rename = "type")]
    pub kind: ActorType,
}

/// One row of the event log.
///
/// It has no repository, because the log is read and written one repository at a
/// time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub subject_type: SubjectType,
    pub subject_number: u64,
    pub kind: EventKind,
    pub occurred_at: Timestamp,
    /// GitHub's node id, or a key built from the event for the kinds GitHub gives
    /// no id. It is unique on one subject, so a second sync adds nothing.
    pub source_id: String,
    /// `None` for an account GitHub has deleted, for a commit, and for a close or
    /// merge that is missing from the timeline and built from the pull request.
    pub actor: Option<Actor>,
}

/// What happened, and what GitHub said about it.
///
/// Every kind is a fact. A conclusion such as "stale" cannot be one, because a row
/// in the log is never revised.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EventKind {
    /// GitHub has no event for this, so it is built from the pull request.
    Opened {
        /// The title at the time. [`EventKind::Renamed`] has each later one.
        title: String,
        draft: bool,
    },
    Renamed {
        before: String,
        after: String,
    },
    ReadyForReview,
    ConvertToDraft,
    Reopened,
    /// A merge also closes the pull request, so `Closed` and `Merged` can share a
    /// timestamp. The reason is `None` for a pull request, because only an issue
    /// has one.
    Closed(Option<IssueStateReason>),
    Merged,
    /// Dated by the committer date, set by the committer's clock when the commit is
    /// made, so it can be earlier than the pull request.
    Commit {
        oid: String,
    },
    ForcePushed,
    Review(ReviewState),
    /// `None` where GitHub names neither a user nor a team.
    ReviewRequested(Option<Actor>),
    /// `None` where GitHub names neither a user nor a team.
    ReviewRequestRemoved(Option<Actor>),
    ReviewDismissed {
        /// The only record of the state the review held, because GitHub overwrites
        /// it.
        previous_state: ReviewState,
        review_id: String,
    },
    Assigned(Actor),
    Unassigned(Actor),
    Labeled {
        name: String,
    },
    Unlabeled {
        name: String,
    },
    Comment,
    CrossReferenced {
        source_type: SubjectType,
        source_number: u64,
    },
}

/// A stored event kind or payload that does not decode.
#[derive(Debug, thiserror::Error)]
pub enum DecodeError {
    #[error("unknown event kind {0:?}")]
    UnknownKind(String),
    #[error("{kind} carries no payload, but the row has {payload}")]
    UnexpectedPayload { kind: String, payload: String },
    #[error("cannot read the payload of {kind}: {source}")]
    Payload {
        kind: String,
        source: serde_json::Error,
    },
}

// The payloads with named fields, as stored. `EventKind` has the same fields, but
// serde cannot read them into it: a kind without a payload is stored as `{}`,
// which serde rejects for a variant without fields.

#[derive(Serialize, Deserialize)]
struct Opened {
    title: String,
    draft: bool,
}

#[derive(Serialize, Deserialize)]
struct Renamed {
    before: String,
    after: String,
}

#[derive(Serialize, Deserialize)]
struct Closed {
    reason: IssueStateReason,
}

#[derive(Serialize, Deserialize)]
struct Commit {
    oid: String,
}

#[derive(Serialize, Deserialize)]
struct Review {
    state: ReviewState,
}

#[derive(Serialize, Deserialize)]
struct Dismissal {
    previous_state: ReviewState,
    review_id: String,
}

#[derive(Serialize, Deserialize)]
struct Label {
    name: String,
}

#[derive(Serialize, Deserialize)]
struct CrossReference {
    source_type: SubjectType,
    source_number: u64,
}

impl EventKind {
    /// The name in the `kind` column.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Opened { .. } => "opened",
            Self::Renamed { .. } => "renamed",
            Self::ReadyForReview => "ready_for_review",
            Self::ConvertToDraft => "convert_to_draft",
            Self::Reopened => "reopened",
            Self::Closed(_) => "closed",
            Self::Merged => "merged",
            Self::Commit { .. } => "commit",
            Self::ForcePushed => "force_pushed",
            Self::Review(_) => "review",
            Self::ReviewRequested(_) => "review_requested",
            Self::ReviewRequestRemoved(_) => "review_request_removed",
            Self::ReviewDismissed { .. } => "review_dismissed",
            Self::Assigned(_) => "assigned",
            Self::Unassigned(_) => "unassigned",
            Self::Labeled { .. } => "labeled",
            Self::Unlabeled { .. } => "unlabeled",
            Self::Comment => "comment",
            Self::CrossReferenced { .. } => "cross_referenced",
        }
    }

    /// The object in the `payload` column, which is empty for a kind that carries
    /// nothing.
    #[must_use]
    pub fn payload(&self) -> Map<String, Value> {
        match self.clone() {
            Self::ReadyForReview
            | Self::ConvertToDraft
            | Self::Reopened
            | Self::Closed(None)
            | Self::Merged
            | Self::ForcePushed
            | Self::ReviewRequested(None)
            | Self::ReviewRequestRemoved(None)
            | Self::Comment => Map::new(),
            Self::Opened { title, draft } => object(&Opened { title, draft }),
            Self::Renamed { before, after } => object(&Renamed { before, after }),
            Self::Closed(Some(reason)) => object(&Closed { reason }),
            Self::Commit { oid } => object(&Commit { oid }),
            Self::Review(state) => object(&Review { state }),
            Self::ReviewRequested(Some(actor))
            | Self::ReviewRequestRemoved(Some(actor))
            | Self::Assigned(actor)
            | Self::Unassigned(actor) => object(&actor),
            Self::ReviewDismissed {
                previous_state,
                review_id,
            } => object(&Dismissal {
                previous_state,
                review_id,
            }),
            Self::Labeled { name } | Self::Unlabeled { name } => object(&Label { name }),
            Self::CrossReferenced {
                source_type,
                source_number,
            } => object(&CrossReference {
                source_type,
                source_number,
            }),
        }
    }

    /// Reads a row's `kind` and `payload` columns.
    ///
    /// # Errors
    ///
    /// If the kind is unknown, if a payload is missing a field or has a value of
    /// the wrong type, or if a kind that carries nothing has a payload.
    pub fn decode(kind: &str, payload: Map<String, Value>) -> Result<Self, DecodeError> {
        Ok(match kind {
            "opened" => {
                let Opened { title, draft } = fields(kind, payload)?;
                Self::Opened { title, draft }
            }
            "renamed" => {
                let Renamed { before, after } = fields(kind, payload)?;
                Self::Renamed { before, after }
            }
            "ready_for_review" => empty(kind, payload, Self::ReadyForReview)?,
            "convert_to_draft" => empty(kind, payload, Self::ConvertToDraft)?,
            "reopened" => empty(kind, payload, Self::Reopened)?,
            "closed" => {
                let closed: Option<Closed> = optional(kind, payload)?;
                Self::Closed(closed.map(|closed| closed.reason))
            }
            "merged" => empty(kind, payload, Self::Merged)?,
            "commit" => {
                let Commit { oid } = fields(kind, payload)?;
                Self::Commit { oid }
            }
            "force_pushed" => empty(kind, payload, Self::ForcePushed)?,
            "review" => {
                let Review { state } = fields(kind, payload)?;
                Self::Review(state)
            }
            "review_requested" => Self::ReviewRequested(optional(kind, payload)?),
            "review_request_removed" => Self::ReviewRequestRemoved(optional(kind, payload)?),
            "review_dismissed" => {
                let Dismissal {
                    previous_state,
                    review_id,
                } = fields(kind, payload)?;
                Self::ReviewDismissed {
                    previous_state,
                    review_id,
                }
            }
            "assigned" => Self::Assigned(fields(kind, payload)?),
            "unassigned" => Self::Unassigned(fields(kind, payload)?),
            "labeled" => {
                let Label { name } = fields(kind, payload)?;
                Self::Labeled { name }
            }
            "unlabeled" => {
                let Label { name } = fields(kind, payload)?;
                Self::Unlabeled { name }
            }
            "comment" => empty(kind, payload, Self::Comment)?,
            "cross_referenced" => {
                let CrossReference {
                    source_type,
                    source_number,
                } = fields(kind, payload)?;
                Self::CrossReferenced {
                    source_type,
                    source_number,
                }
            }
            _ => return Err(DecodeError::UnknownKind(kind.to_string())),
        })
    }
}

fn object(payload: &impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(payload) {
        Ok(Value::Object(map)) => map,
        other => unreachable!("a struct with named fields is an object, got {other:?}"),
    }
}

fn fields<T: DeserializeOwned>(kind: &str, payload: Map<String, Value>) -> Result<T, DecodeError> {
    serde_json::from_value(Value::Object(payload)).map_err(|source| DecodeError::Payload {
        kind: kind.to_string(),
        source,
    })
}

fn optional<T: DeserializeOwned>(
    kind: &str,
    payload: Map<String, Value>,
) -> Result<Option<T>, DecodeError> {
    if payload.is_empty() {
        return Ok(None);
    }
    fields(kind, payload).map(Some)
}

fn empty(
    kind: &str,
    payload: Map<String, Value>,
    event: EventKind,
) -> Result<EventKind, DecodeError> {
    if payload.is_empty() {
        return Ok(event);
    }
    Err(DecodeError::UnexpectedPayload {
        kind: kind.to_string(),
        payload: Value::Object(payload).to_string(),
    })
}
