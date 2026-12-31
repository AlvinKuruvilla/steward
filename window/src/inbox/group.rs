//! The groups of the inbox.

use jiff::Timestamp;
use steward::views::Standing;
use steward_core::state::BlockedOn;

use crate::holds::on_hold;

/// One group of the inbox. A pull request is in exactly one.
///
/// A pull request waiting on a review, unless it is on hold or a bot opened it, is placed
/// by the last maintainer reply. A maintainer's comment can change its group but does not
/// take it off the list, so one answered with "will look" and then forgotten stays in view.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    WaitingAgain,
    Replied,
    NeverAnswered,
    /// Waiting on a review, in a repository whose maintainers are not known.
    NeedsReview,
    ReadyToMerge,
    WithTheAuthor,
    NoRule,
    Nobody,
    OnHold,
    Bots,
}

impl Group {
    /// In the order the inbox shows them.
    const ALL: [Self; 10] = [
        Self::WaitingAgain,
        Self::Replied,
        Self::NeverAnswered,
        Self::NeedsReview,
        Self::ReadyToMerge,
        Self::WithTheAuthor,
        Self::NoRule,
        Self::Nobody,
        Self::OnHold,
        Self::Bots,
    ];

    pub fn of(standing: &Standing) -> Self {
        if on_hold(standing) {
            return Self::OnHold;
        }
        if standing.author_is_bot {
            return Self::Bots;
        }
        match standing.blocked_on {
            BlockedOn::Reviewer => match &standing.reply {
                Some(reply) if reply.author_active_at.is_some() => Self::WaitingAgain,
                Some(_) => Self::Replied,
                None if standing.maintainers_known => Self::NeverAnswered,
                None => Self::NeedsReview,
            },
            BlockedOn::Merger => Self::ReadyToMerge,
            BlockedOn::Author => Self::WithTheAuthor,
            BlockedOn::Unknown => Self::NoRule,
            BlockedOn::Nobody => Self::Nobody,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::WaitingAgain => "Waiting on you again",
            Self::Replied => "Replied, nothing since",
            Self::NeverAnswered => "Never answered",
            Self::NeedsReview => "Needs a review",
            Self::ReadyToMerge => "Ready to merge",
            Self::WithTheAuthor => "With the author",
            Self::NoRule => "No rule",
            Self::Nobody => "Nobody",
            Self::OnHold => "On hold",
            Self::Bots => "Bots",
        }
    }

    pub fn note(self) -> &'static str {
        match self {
            Self::WaitingAgain => "the author has been active since the last maintainer reply",
            Self::Replied => "a maintainer replied, and the review is still owed",
            Self::NeverAnswered => "no maintainer has commented or reviewed",
            Self::NeedsReview => {
                "your token cannot list this repository's maintainers, so replies are not tracked"
            }
            Self::ReadyToMerge => "approved and not merged",
            Self::WithTheAuthor => "changes were asked for, or it is a draft",
            Self::NoRule => {
                "no review requested, and no rule in steward.toml says who should have it"
            }
            Self::Nobody => "a rule in steward.toml says nobody holds these",
            Self::OnHold => "set aside until a version, a pull request or a reply",
            Self::Bots => "opened by a machine, waiting on a policy rather than a person",
        }
    }

    /// Whether the group's pull requests wait for a maintainer to review or merge them.
    pub fn needs_you(self) -> bool {
        matches!(
            self,
            Self::WaitingAgain
                | Self::Replied
                | Self::NeverAnswered
                | Self::NeedsReview
                | Self::ReadyToMerge
        )
    }

    /// Whether the group starts closed. Its count is shown all the same, because a hold on
    /// a version that is never tagged does not lift.
    pub fn starts_closed(self) -> bool {
        matches!(self, Self::OnHold | Self::Bots)
    }

    /// When the wait shown on a row began, where that is not when its state began.
    pub fn waiting_since(self, standing: &Standing) -> Option<Timestamp> {
        match self {
            Self::WaitingAgain => standing.reply.as_ref()?.author_active_at,
            Self::Replied => Some(standing.reply.as_ref()?.at),
            Self::OnHold => Some(standing.hold.as_ref()?.placed_at),
            _ => None,
        }
    }
}

/// The groups that have pull requests, each with the longest wait first.
///
/// A pull request is given by its index in the queue.
pub fn grouped(queue: &[Standing]) -> Vec<(Group, Vec<usize>)> {
    Group::ALL
        .into_iter()
        .filter_map(|group| {
            let mut rows: Vec<usize> = (0..queue.len())
                .filter(|&row| Group::of(&queue[row]) == group)
                .collect();
            rows.sort_by_key(|&row| {
                let standing = &queue[row];
                group.waiting_since(standing).unwrap_or(standing.since)
            });
            (!rows.is_empty()).then_some((group, rows))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use steward::views::{Held, LastReply, Until};
    use steward_core::state::{Derivation, WorkflowState};

    use super::*;

    fn at(second: i64) -> Timestamp {
        Timestamp::from_second(second).expect("the second is in range")
    }

    fn standing(number: u64, blocked_on: BlockedOn) -> Standing {
        Standing {
            number,
            title: None,
            state: WorkflowState::ReviewWait,
            blocked_on,
            derivation: Derivation::Event,
            since: at(100),
            author: Some("ada".to_owned()),
            author_is_bot: false,
            labels: Vec::new(),
            comments: 0,
            last_kind: None,
            last_actor: None,
            last_at: None,
            maintainers_known: true,
            reply: None,
            hold: None,
        }
    }

    fn reply(second: i64, author_active_at: Option<i64>) -> Option<LastReply> {
        Some(LastReply {
            by: "grace".to_owned(),
            at: at(second),
            author_active_at: author_active_at.map(at),
        })
    }

    #[test]
    fn a_review_is_placed_by_the_last_reply() {
        let review = || standing(1, BlockedOn::Reviewer);
        let answered = Standing {
            reply: reply(200, None),
            ..review()
        };
        let active_again = Standing {
            reply: reply(200, Some(300)),
            ..review()
        };
        let unknown = Standing {
            maintainers_known: false,
            ..review()
        };
        assert_eq!(Group::of(&review()), Group::NeverAnswered);
        assert_eq!(Group::of(&answered), Group::Replied);
        assert_eq!(Group::of(&active_again), Group::WaitingAgain);
        assert_eq!(Group::of(&unknown), Group::NeedsReview);
    }

    #[test]
    fn only_a_standing_hold_sets_a_pull_request_aside() {
        let held = |lifted_at: Option<Timestamp>| Standing {
            author_is_bot: true,
            hold: Some(Held {
                until: Until::Pull { number: 7 },
                placed_at: at(150),
                lifted_at,
                lifted_by: lifted_at.map(|_| "MERGED".to_owned()),
            }),
            ..standing(1, BlockedOn::Reviewer)
        };
        assert_eq!(Group::of(&held(None)), Group::OnHold);
        assert_eq!(Group::of(&held(Some(at(160)))), Group::Bots);
    }

    #[test]
    fn a_group_is_ordered_by_the_wait_it_shows() {
        let queue = [
            Standing {
                since: at(10),
                reply: reply(500, None),
                ..standing(1, BlockedOn::Reviewer)
            },
            Standing {
                since: at(20),
                reply: reply(400, None),
                ..standing(2, BlockedOn::Reviewer)
            },
            standing(3, BlockedOn::Merger),
        ];
        let expected = [(Group::Replied, vec![1, 0]), (Group::ReadyToMerge, vec![2])];
        assert_eq!(grouped(&queue), expected);
    }
}
