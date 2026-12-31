//! Puts a pull request's events in words, and each state after the event that caused it.
//!
//! The rules are those of `web/src/components/timeline.tsx`, except that a state is still
//! placed when another event shares its second with the opening.

use jiff::Timestamp;
use scraper::{Html, Node};
use serde_json::Value;
use steward::views::{Episode, Moment};

/// A line of the timeline.
pub enum Entry {
    /// Consecutive events of one kind by one account, by index into the events.
    Run(Vec<usize>),
    /// By index into the episodes.
    Episode(usize),
}

/// Kinds that repeat in bursts. Others keep a line each, and so do a person's comments.
const GROUPED: [&str; 6] = [
    "commit",
    "force_pushed",
    "comment",
    "labeled",
    "unlabeled",
    "cross_referenced",
];

pub fn entries(events: &[Moment], episodes: &[Episode]) -> Vec<Entry> {
    // GitHub closes a pull request when it merges, so a close next to the merge repeats it.
    let merged = |index: Option<usize>| {
        index
            .and_then(|index| events.get(index))
            .is_some_and(|event| event.kind == "merged")
    };
    let shown: Vec<usize> = (0..events.len())
        .filter(|&index| {
            events[index].kind != "closed"
                || !(merged(index.checked_sub(1)) || merged(Some(index + 1)))
        })
        .collect();

    let mut found = Vec::new();
    let mut next = 0;
    let mut opened = false;
    for (position, &index) in shown.iter().enumerate() {
        let event = &events[index];
        match found.last_mut() {
            Some(Entry::Run(run)) if joins(&events[run[0]], event) => run.push(index),
            _ => found.push(Entry::Run(vec![index])),
        }

        // Commits can be older than the pull request. Its first state is held back until
        // the opening, or it would sit above the line saying it was opened.
        opened |= event.kind == "opened";
        if !opened {
            continue;
        }
        // Events can share a second, so a state waits for the last event at its start time.
        let following = shown
            .get(position + 1)
            .map(|&index| events[index].occurred_at);
        while let Some(episode) = episodes.get(next)
            && episode.start <= event.occurred_at
            && following.is_none_or(|at| at > episode.start)
        {
            found.push(Entry::Episode(next));
            next += 1;
        }
    }
    found
}

fn joins(first: &Moment, event: &Moment) -> bool {
    GROUPED.contains(&event.kind)
        && (event.kind != "comment" || event.actor_is_bot)
        && first.kind == event.kind
        && first.actor == event.actor
}

/// How long passed, in one unit: minutes under an hour, hours under two days, then days.
pub fn since(when: Timestamp, until: Option<Timestamp>) -> String {
    let end = until.unwrap_or_else(Timestamp::now);
    shown((end.as_second() - when.as_second()).max(0))
}

/// A number of seconds, in the units of [`since`].
pub fn shown(seconds: i64) -> String {
    let minutes = seconds as f64 / 60.;
    if minutes < 1. {
        "<1m".to_owned()
    } else if minutes < 60. {
        format!("{}m", minutes.round())
    } else if minutes < 60. * 48. {
        format!("{}h", (minutes / 60.).round())
    } else {
        format!("{}d", (minutes / 1440.).round())
    }
}

/// What happened, to follow the actor's login.
///
/// A `commit` run's hashes are left out, because the caller draws the latest three as
/// links.
pub fn says(run: &[&Moment]) -> String {
    let count = run.len();
    let Some(last) = run.last() else {
        return String::new();
    };
    let field = |name: &str| last.payload.get(name).and_then(Value::as_str);
    match last.kind {
        "opened" if last.payload.get("draft") == Some(&Value::Bool(true)) => {
            "opened this as a draft".to_owned()
        }
        "opened" => "opened this".to_owned(),
        "comment" if count == 1 => "commented".to_owned(),
        "comment" => format!("left {count} comments"),
        "review" => match field("state") {
            Some("APPROVED") => "approved this",
            Some("CHANGES_REQUESTED") => "requested changes",
            Some("DISMISSED") => "left a review that was later dismissed",
            _ => "left review comments",
        }
        .to_owned(),
        "commit" => match count {
            1 => "1 commit".to_owned(),
            2 | 3 => format!("{count} commits"),
            _ => format!("{count} commits, latest"),
        },
        "force_pushed" if count == 1 => "force-pushed".to_owned(),
        "force_pushed" => format!("force-pushed {count} times"),
        "labeled" => format!("added {}", names(run, "name", "")),
        "unlabeled" => format!("removed {}", names(run, "name", "")),
        "cross_referenced" => format!("mentioned this in {}", names(run, "source_number", "#")),
        "renamed" => format!(
            "changed the title from “{}”",
            field("before").unwrap_or_default()
        ),
        "review_requested" => {
            format!(
                "asked {} for a review",
                field("name").unwrap_or("a reviewer")
            )
        }
        "review_request_removed" => format!(
            "withdrew the review request to {}",
            field("name").unwrap_or("a reviewer")
        ),
        "review_dismissed" => "dismissed a review".to_owned(),
        "assigned" => format!("assigned {}", field("name").unwrap_or("an account")),
        "unassigned" => format!("unassigned {}", field("name").unwrap_or("an account")),
        "ready_for_review" => "marked this ready for review".to_owned(),
        "convert_to_draft" => "turned this back into a draft".to_owned(),
        "merged" => "merged this".to_owned(),
        "closed" => "closed this".to_owned(),
        "reopened" => "reopened this".to_owned(),
        kind => kind.replace('_', " "),
    }
}

fn names(run: &[&Moment], field: &str, prefix: &str) -> String {
    let mut all: Vec<String> = Vec::new();
    for event in run {
        let name = match event.payload.get(field) {
            Some(Value::String(name)) => format!("{prefix}{name}"),
            Some(value) => format!("{prefix}{value}"),
            None => continue,
        };
        if !all.contains(&name) {
            all.push(name);
        }
    }
    all.join(", ")
}

/// The start of a text on one line, without the parts it quotes.
pub fn first_words(html: &str) -> String {
    let mut text = String::new();
    read(*Html::parse_fragment(html).root_element(), &mut text);
    let words: Vec<&str> = text.split_whitespace().collect();
    // 200 characters is more than one line of the timeline can show.
    words.join(" ").chars().take(200).collect()
}

fn read(node: ego_tree::NodeRef<'_, Node>, into: &mut String) {
    for child in node.children() {
        match child.value() {
            Node::Text(text) => into.push_str(text),
            Node::Element(element) if element.name() != "blockquote" => {
                read(child, into);
                // Keeps the last word of one block off the first word of the next.
                if matches!(
                    element.name(),
                    "p" | "li"
                        | "div"
                        | "pre"
                        | "td"
                        | "th"
                        | "br"
                        | "h1"
                        | "h2"
                        | "h3"
                        | "h4"
                        | "h5"
                        | "h6"
                ) {
                    into.push(' ');
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;
    use steward_core::state::{BlockedOn, Derivation, WorkflowState};

    use super::*;

    fn at(minute: i64) -> Timestamp {
        Timestamp::from_second(minute * 60).expect("a small timestamp is in range")
    }

    fn event(kind: &'static str, actor: &str, minute: i64) -> Moment {
        Moment {
            id: format!("{kind}:{minute}"),
            kind,
            occurred_at: at(minute),
            actor: Some(actor.to_owned()),
            actor_is_bot: actor.ends_with("[bot]"),
            actor_is_maintainer: false,
            payload: serde_json::Map::new(),
        }
    }

    fn episode(start: i64) -> Episode {
        Episode {
            start: at(start),
            end: None,
            state: WorkflowState::ReviewWait,
            blocked_on: BlockedOn::Reviewer,
            derivation: Derivation::Event,
        }
    }

    /// Each run as `kind` or `kind*count`, and each episode as `state`.
    fn outline(events: &[Moment], episodes: &[Episode]) -> Vec<String> {
        entries(events, episodes)
            .iter()
            .map(|entry| match entry {
                Entry::Episode(_) => "state".to_owned(),
                Entry::Run(run) if run.len() == 1 => events[run[0]].kind.to_owned(),
                Entry::Run(run) => format!("{}*{}", events[run[0]].kind, run.len()),
            })
            .collect()
    }

    #[test]
    fn only_bots_have_their_comments_joined() {
        let events = [
            event("opened", "ana", 0),
            event("comment", "ana", 1),
            event("comment", "ana", 2),
            event("comment", "ci[bot]", 3),
            event("comment", "ci[bot]", 4),
        ];
        let expected = ["opened", "comment", "comment", "comment*2"];
        assert_eq!(outline(&events, &[]), expected);
    }

    #[test]
    fn a_state_splits_a_run_of_commits() {
        let events = [
            event("opened", "ana", 0),
            event("commit", "ana", 1),
            event("commit", "ana", 2),
            event("commit", "ana", 3),
        ];
        let expected = ["opened", "state", "commit*2", "state", "commit"];
        assert_eq!(outline(&events, &[episode(0), episode(2)]), expected);
    }

    #[test]
    fn the_first_state_waits_for_the_opening() {
        let events = [event("commit", "ana", 0), event("opened", "ana", 5)];
        let expected = ["commit", "opened", "state"];
        assert_eq!(outline(&events, &[episode(0)]), expected);
    }

    #[test]
    fn a_state_follows_every_event_of_its_second() {
        let events = [
            event("opened", "ana", 0),
            event("labeled", "ana", 0),
            event("comment", "ben", 1),
        ];
        let expected = ["opened", "labeled", "state", "comment"];
        assert_eq!(outline(&events, &[episode(0)]), expected);
    }

    #[test]
    fn a_close_is_left_out_only_beside_a_merge() {
        let merged = [event("merged", "ana", 1), event("closed", "ana", 1)];
        assert_eq!(outline(&merged, &[]), ["merged"]);
        let closed = [event("closed", "ana", 1), event("reopened", "ana", 2)];
        assert_eq!(outline(&closed, &[]), ["closed", "reopened"]);
    }

    #[test]
    fn a_label_added_twice_is_named_once() {
        let mut events = [0, 1, 2].map(|minute| event("labeled", "ana", minute));
        for (event, name) in events.iter_mut().zip(["bug", "ui", "bug"]) {
            event.payload.insert("name".to_owned(), json!(name));
        }
        assert_eq!(says(&events.each_ref()), "added bug, ui");
    }

    #[test]
    fn a_preview_skips_quotes_and_keeps_blocks_apart() {
        let html = "<blockquote><p>old</p></blockquote><p>One &amp; two</p><ul><li>three</li></ul>";
        assert_eq!(first_words(html), "One & two three");
    }

    #[test]
    fn the_unit_changes_after_an_hour_and_after_two_days() {
        let shown = [30, 59 * 60, 60 * 60, 47 * 3600, 48 * 3600].map(shown);
        assert_eq!(shown, ["<1m", "59m", "1h", "47h", "2d"]);
    }
}
