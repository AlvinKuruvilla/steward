//! The words for a hold: what it waits for, and what lifted it.

use steward::views::{Held, Standing, Until};

use crate::events::since;

/// The emoji for each reaction, by its name in GitHub's GraphQL API.
const REACTIONS: [(&str, &str); 8] = [
    ("THUMBS_UP", "👍"),
    ("THUMBS_DOWN", "👎"),
    ("LAUGH", "😄"),
    ("HOORAY", "🎉"),
    ("CONFUSED", "😕"),
    ("HEART", "❤️"),
    ("ROCKET", "🚀"),
    ("EYES", "👀"),
];

/// Whether a pull request is set aside now. A lifted hold sets nothing aside.
pub fn on_hold(standing: &Standing) -> bool {
    standing
        .hold
        .as_ref()
        .is_some_and(|hold| hold.lifted_at.is_none())
}

pub fn waiting_for(until: &Until) -> String {
    match until {
        Until::Version { version } => format!("until {version} is tagged"),
        Until::Pull { number } => format!("until #{number} is merged or closed"),
        Until::Reply { login } => format!("until {login} replies"),
    }
}

/// What lifted a hold, or `None` while it stands.
pub fn lifted_by(hold: &Held) -> Option<String> {
    let ago = format!("{} ago", since(hold.lifted_at?, None));
    let by = hold.lifted_by.as_deref()?;
    Some(match &hold.until {
        Until::Version { .. } => format!("{by} tagged {ago}"),
        Until::Pull { number } if by == "MERGED" => format!("#{number} merged {ago}"),
        Until::Pull { number } => format!("#{number} closed without merging {ago}"),
        Until::Reply { login } => match by {
            "comment" => format!("{login} commented {ago}"),
            "review" => format!("{login} reviewed {ago}"),
            _ => {
                let emoji = REACTIONS.iter().find(|(name, _)| *name == by);
                let emoji = emoji.map_or(by, |(_, emoji)| emoji);
                format!("{login} reacted {emoji} {ago}")
            }
        },
    })
}

#[cfg(test)]
mod tests {
    use jiff::{SignedDuration, Timestamp};

    use super::*;

    #[test]
    fn a_lifted_hold_names_what_lifted_it() {
        let lifted = |until, by: &str| {
            let now = Timestamp::now();
            lifted_by(&Held {
                until,
                placed_at: now - SignedDuration::from_hours(100),
                lifted_at: Some(now - SignedDuration::from_hours(3)),
                lifted_by: Some(by.to_owned()),
            })
        };
        let pull = Until::Pull { number: 7 };
        let reply = Until::Reply {
            login: "ada".to_owned(),
        };
        for (until, by, words) in [
            (&pull, "MERGED", "#7 merged 3h ago"),
            (&pull, "CLOSED", "#7 closed without merging 3h ago"),
            (&reply, "comment", "ada commented 3h ago"),
            (&reply, "review", "ada reviewed 3h ago"),
            (&reply, "HEART", "ada reacted ❤️ 3h ago"),
        ] {
            assert_eq!(lifted(until.clone(), by).as_deref(), Some(words));
        }
    }

    #[test]
    fn a_standing_hold_was_lifted_by_nothing() {
        let hold = Held {
            until: Until::Pull { number: 7 },
            placed_at: Timestamp::now(),
            lifted_at: None,
            lifted_by: None,
        };
        assert_eq!(lifted_by(&hold), None);
    }
}
