//! Works out who a pull request is waiting on, from its events and the
//! repository's rules.
//!
//! The same events, rules and maintainer list always give the same answer.
//!
//! Failing checks and merge conflicts are not among the states, because the event
//! log holds neither.

use alloc::collections::BTreeSet;
use alloc::string::String;
use alloc::vec::Vec;

use jiff::Timestamp;
use serde::Serialize;

use crate::model::{Actor, Event, EventKind, ReviewState};
use crate::policy::{Holder, Policy};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum WorkflowState {
    Draft,
    /// Open, with no review request, approval or request for changes.
    Untriaged,
    ReviewWait,
    ChangesRequested,
    /// Commits arrived after an approval or a request for changes.
    ReReviewWait,
    Approved,
    Merged,
    Closed,
}

impl WorkflowState {
    /// Whether the pull request is merged or closed.
    #[must_use]
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Merged | Self::Closed)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BlockedOn {
    Author,
    Reviewer,
    /// Whoever can merge an approved pull request.
    Merger,
    Nobody,
    Unknown,
}

/// Where an answer came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Derivation {
    Event,
    /// A rule in `steward.toml`.
    Policy,
    /// Neither the events nor a rule gave an answer.
    Unknown,
}

/// A state, who it is blocked on, and where that answer came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Standing {
    pub state: WorkflowState,
    pub blocked_on: BlockedOn,
    pub derivation: Derivation,
}

impl Standing {
    const DRAFT: Self = Self::from_events(WorkflowState::Draft, BlockedOn::Author);
    const REVIEW_WAIT: Self = Self::from_events(WorkflowState::ReviewWait, BlockedOn::Reviewer);
    const CHANGES_REQUESTED: Self =
        Self::from_events(WorkflowState::ChangesRequested, BlockedOn::Author);
    const RE_REVIEW_WAIT: Self =
        Self::from_events(WorkflowState::ReReviewWait, BlockedOn::Reviewer);
    const APPROVED: Self = Self::from_events(WorkflowState::Approved, BlockedOn::Merger);
    const MERGED: Self = Self::from_events(WorkflowState::Merged, BlockedOn::Nobody);
    const CLOSED: Self = Self::from_events(WorkflowState::Closed, BlockedOn::Nobody);

    const fn from_events(state: WorkflowState, blocked_on: BlockedOn) -> Self {
        Self {
            state,
            blocked_on,
            derivation: Derivation::Event,
        }
    }

    /// Events do not say who holds an untriaged pull request. A rule can.
    const fn untriaged(rule: Holder) -> Self {
        let (blocked_on, derivation) = match rule {
            Holder::Reviewer => (BlockedOn::Reviewer, Derivation::Policy),
            Holder::Nobody => (BlockedOn::Nobody, Derivation::Policy),
            Holder::Unknown => (BlockedOn::Unknown, Derivation::Unknown),
        };
        Self {
            state: WorkflowState::Untriaged,
            blocked_on,
            derivation,
        }
    }
}

/// A stretch of time a pull request spent in one standing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Interval {
    pub start: Timestamp,
    /// `None` for the last interval, even if the pull request is finished.
    pub end: Option<Timestamp>,
    pub standing: Standing,
}

/// Every interval a pull request has been through, oldest first.
///
/// An approval or a request for changes counts only from a maintainer or from an
/// account asked to review. With `maintainers` as `None` it counts from any
/// account.
#[must_use]
pub fn fold(
    events: &[Event],
    policy: &Policy,
    maintainers: Option<&BTreeSet<String>>,
) -> Vec<Interval> {
    let mut ordered: Vec<&Event> = events.iter().collect();
    // Events can share a second. The sort keeps their order, except that the
    // opening comes first.
    ordered.sort_by_key(|event| {
        let opens = matches!(event.kind, EventKind::Opened { .. });
        (event.occurred_at, !opens)
    });
    let Some(first) = ordered.first() else {
        return Vec::new();
    };

    let untriaged = Standing::untriaged(
        if author(&ordered).is_some_and(|author| policy.is_bot(author)) {
            policy.bots_unrequested_open
        } else {
            policy.unrequested_open
        },
    );
    let opened_as_draft = ordered
        .iter()
        .any(|event| matches!(event.kind, EventKind::Opened { draft: true, .. }));

    // `closed` is kept apart from `standing` so that reviews and pushes arriving
    // while the pull request is closed still update `standing`, which reopening
    // then shows.
    let mut standing = if opened_as_draft {
        Standing::DRAFT
    } else {
        untriaged
    };
    let mut closed = false;
    // Whether a review was requested and the requests have not all been withdrawn.
    // An answered request still counts.
    let mut requested = false;
    // Requests still open, by login or team slug. A person's approval or request
    // for changes answers the review request made of them. A team's review request
    // stays open until it is withdrawn, because a review names the person and not
    // the team.
    let mut asked: BTreeSet<&str> = BTreeSet::new();
    // Everyone asked, less those whose request was withdrawn. Unlike `asked`,
    // answering a request does not remove a login, so a second review after new
    // commits still counts.
    let mut invited: BTreeSet<&str> = BTreeSet::new();
    // The standing to go back to if every request is withdrawn while the pull
    // request is still waiting for a review.
    let mut unasked = untriaged;

    let mut intervals = Vec::new();
    let mut shown = standing;
    let mut start = first.occurred_at;

    for event in ordered {
        match &event.kind {
            EventKind::ConvertToDraft => standing = Standing::DRAFT,

            EventKind::ReadyForReview => {
                unasked = untriaged;
                standing = if requested {
                    Standing::REVIEW_WAIT
                } else {
                    untriaged
                };
            }

            // A request to a bot asks no person. Counting it would leave the pull
            // request waiting on a reviewer after the bot had commented, because a
            // review that only comments ends no wait.
            EventKind::ReviewRequested(Some(reviewer)) if !policy.is_bot(reviewer) => {
                requested = true;
                asked.insert(&reviewer.name);
                invited.insert(&reviewer.name);
                if standing != Standing::DRAFT && standing != Standing::REVIEW_WAIT {
                    unasked = standing;
                    standing = Standing::REVIEW_WAIT;
                }
            }

            EventKind::ReviewRequestRemoved(Some(reviewer)) => {
                if asked.remove(reviewer.name.as_str()) {
                    invited.remove(reviewer.name.as_str());
                    if asked.is_empty() {
                        requested = false;
                        if standing == Standing::REVIEW_WAIT {
                            standing = unasked;
                        }
                    }
                }
            }

            EventKind::Review(
                verdict @ (ReviewState::Approved | ReviewState::ChangesRequested),
            ) => {
                let reviewer = event.actor.as_ref().map(|actor| actor.name.as_str());
                // GitHub lets any account approve a public pull request. Counting
                // an outsider's approval would drop the pull request from the
                // maintainers' review queue unreviewed.
                let counts = maintainers.is_none_or(|maintainers| {
                    reviewer
                        .is_some_and(|login| maintainers.contains(login) || invited.contains(login))
                });
                if counts {
                    standing = if *verdict == ReviewState::Approved {
                        Standing::APPROVED
                    } else {
                        Standing::CHANGES_REQUESTED
                    };
                    if let Some(login) = reviewer {
                        asked.remove(login);
                    }
                }
            }

            // A commit or force push answers an approval or a request for changes.
            EventKind::Commit { .. } | EventKind::ForcePushed => {
                if standing == Standing::CHANGES_REQUESTED || standing == Standing::APPROVED {
                    standing = Standing::RE_REVIEW_WAIT;
                }
            }

            EventKind::Closed(_) => closed = true,
            EventKind::Reopened => closed = false,

            // `Merged` is handled below, because it ends the loop. The others
            // change no standing. They are listed so that adding a kind to
            // `EventKind` fails to compile until it is placed here or above.
            EventKind::Merged
            | EventKind::Opened { .. }
            | EventKind::Renamed { .. }
            | EventKind::Review(_)
            | EventKind::ReviewRequested(_)
            | EventKind::ReviewRequestRemoved(None)
            | EventKind::ReviewDismissed { .. }
            | EventKind::Assigned(_)
            | EventKind::Unassigned(_)
            | EventKind::Labeled { .. }
            | EventKind::Unlabeled { .. }
            | EventKind::Comment
            | EventKind::CrossReferenced { .. } => {}
        }

        let merged = event.kind == EventKind::Merged;
        let now = if merged {
            Standing::MERGED
        } else if closed {
            Standing::CLOSED
        } else {
            standing
        };
        if now != shown {
            // Events can share a second, so a standing can be replaced the moment
            // it starts. No interval is recorded for it.
            if event.occurred_at > start {
                intervals.push(Interval {
                    start,
                    end: Some(event.occurred_at),
                    standing: shown,
                });
            }
            shown = now;
            start = event.occurred_at;
        }
        // Merging also closes, sometimes in the same second. Stopping here keeps a
        // `Closed` that sorts after its `Merged` from replacing it.
        if merged {
            break;
        }
    }

    intervals.push(Interval {
        start,
        end: None,
        standing: shown,
    });
    intervals
}

/// Where a pull request stands now, or `None` if it has no events.
#[must_use]
pub fn current(
    events: &[Event],
    policy: &Policy,
    maintainers: Option<&BTreeSet<String>>,
) -> Option<Interval> {
    fold(events, policy, maintainers).pop()
}

/// The account that opened the pull request, unless GitHub has deleted it.
fn author<'a>(ordered: &[&'a Event]) -> Option<&'a Actor> {
    ordered
        .iter()
        .find(|event| matches!(event.kind, EventKind::Opened { .. }))?
        .actor
        .as_ref()
}

fn by_time(events: &[Event]) -> Vec<&Event> {
    let mut ordered: Vec<&Event> = events.iter().collect();
    ordered.sort_by_key(|event| event.occurred_at);
    ordered
}

/// A maintainer's latest comment or review on a pull request they did not open.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reply<'a> {
    pub by: &'a str,
    pub at: Timestamp,
    /// The author's first activity after the reply.
    pub author_active_at: Option<Timestamp>,
}

/// The latest maintainer reply, or `None` if no maintainer has replied.
///
/// Labels, assignments and pushes are not replies, because none of them tells the
/// author anything in words. A maintainer's comments on their own pull request are
/// not replies either.
#[must_use]
pub fn last_reply<'a>(events: &'a [Event], maintainers: &BTreeSet<String>) -> Option<Reply<'a>> {
    let ordered = by_time(events);
    let author = author(&ordered).map(|author| author.name.as_str());

    let mut reply: Option<Reply<'a>> = None;
    for event in ordered {
        let actor = event.actor.as_ref().map(|actor| actor.name.as_str());
        if let Some(by) = actor
            && matches!(event.kind, EventKind::Comment | EventKind::Review(_))
            && actor != author
            && maintainers.contains(by)
        {
            reply = Some(Reply {
                by,
                at: event.occurred_at,
                author_active_at: None,
            });
            continue;
        }
        let Some(reply) = &mut reply else { continue };
        let by_author = match event.kind {
            // GitHub's timeline gives a commit no actor, so every commit counts as
            // the author's, including a maintainer's merge of the base branch.
            EventKind::Commit { .. } => true,
            // What an author does that a maintainer may need to look at.
            EventKind::Comment
            | EventKind::Review(_)
            | EventKind::ReviewRequested(_)
            | EventKind::ReadyForReview
            | EventKind::Reopened
            | EventKind::ForcePushed => author.is_some() && actor == author,
            _ => false,
        };
        if by_author {
            reply.author_active_at.get_or_insert(event.occurred_at);
        }
    }
    reply
}

/// What a queue row shows besides the state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Summary<'a> {
    pub title: Option<&'a str>,
    /// In the order they were added.
    pub labels: Vec<&'a str>,
    pub comments: usize,
    pub author: Option<&'a Actor>,
    pub author_is_bot: bool,
    /// The latest event.
    pub last: Option<&'a Event>,
}

/// Works out the title, labels and the rest of a [`Summary`] from the events.
#[must_use]
pub fn summarise<'a>(events: &'a [Event], policy: &Policy) -> Summary<'a> {
    let ordered = by_time(events);
    let author = author(&ordered);

    let mut title = None;
    let mut labels: Vec<&str> = Vec::new();
    let mut comments = 0;
    for event in &ordered {
        match &event.kind {
            EventKind::Opened { title: opening, .. } => title = Some(opening.as_str()),
            EventKind::Renamed { after, .. } => title = Some(after.as_str()),
            EventKind::Labeled { name } => {
                if !labels.contains(&name.as_str()) {
                    labels.push(name);
                }
            }
            EventKind::Unlabeled { name } => labels.retain(|label| label != name),
            EventKind::Comment => comments += 1,
            _ => {}
        }
    }
    Summary {
        title,
        labels,
        comments,
        author,
        author_is_bot: author.is_some_and(|author| policy.is_bot(author)),
        last: ordered.last().copied(),
    }
}
