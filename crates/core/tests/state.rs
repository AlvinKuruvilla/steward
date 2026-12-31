//! Tests a pull request's workflow state, last reply and summary, on
//! hand-written events and against Python's answers for the recorded ones.

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{event, recorded};
use jiff::{Timestamp, ToSpan};
use serde::Deserialize;
use serde_json::{Value, json};
use steward_core::model::{Actor, ActorType, Event, EventKind, ReviewState, SubjectType};
use steward_core::policy::{Holder, Policy, parse};
use steward_core::state::{
    BlockedOn, Derivation, Reply, Standing, WorkflowState, current, fold, last_reply, summarise,
};

/// What Python answers for each recorded pull request.
/// `tests/test_shared_state.py` fails if the file is out of date.
const ANSWERS: &str = include_str!(
    "../../../tests/__snapshots__/test_shared_state/test_states_match_the_shared_file.jsonl"
);

#[derive(Deserialize)]
struct Case {
    subject_number: u64,
    /// The text of a `steward.toml`.
    rules: String,
    maintainers: Option<BTreeSet<String>>,
    answers: Value,
}

fn answers(events: &[Event], policy: &Policy, maintainers: Option<&BTreeSet<String>>) -> Value {
    let intervals: Vec<Value> = fold(events, policy, maintainers)
        .iter()
        .map(|interval| {
            let Standing {
                state,
                blocked_on,
                derivation,
            } = interval.standing;
            json!([interval.start, interval.end, state, blocked_on, derivation])
        })
        .collect();
    let nobody = BTreeSet::new();
    let reply = last_reply(events, maintainers.unwrap_or(&nobody))
        .map(|reply| json!([reply.by, reply.at, reply.author_active_at]));
    let about = summarise(events, policy);
    let last = about.last.expect("an event");
    json!({
        "intervals": intervals,
        "reply": reply,
        "title": about.title,
        "labels": about.labels,
        "comments": about.comments,
        "author": about.author.map(|author| &author.name),
        "author_is_bot": about.author_is_bot,
        "last": [last.kind.name(), last.actor.as_ref().map(|actor| &actor.name), last.occurred_at],
    })
}

#[test]
fn every_recorded_pull_request_gets_pythons_answers() {
    let mut events: BTreeMap<u64, Vec<Event>> = BTreeMap::new();
    for row in recorded() {
        events
            .entry(row.subject_number)
            .or_default()
            .push(event(&row));
    }
    let mut checked = BTreeSet::new();
    for line in ANSWERS.lines() {
        let case: Case = serde_json::from_str(line).expect("a case");
        let policy = parse(&case.rules)
            .expect("a rule file")
            .remove("precogly/precogly")
            .unwrap_or_default();
        let number = case.subject_number;
        let actual = answers(&events[&number], &policy, case.maintainers.as_ref());
        assert_eq!(actual, case.answers, "#{number}");
        checked.insert(number);
    }
    assert!(checked.iter().eq(events.keys()));
}

fn actor(name: &str, kind: ActorType) -> Actor {
    Actor {
        name: name.to_owned(),
        kind,
    }
}

fn user(name: &str) -> Actor {
    actor(name, ActorType::User)
}

fn at(minute: i64) -> Timestamp {
    "2026-09-01T12:00:00Z"
        .parse::<Timestamp>()
        .expect("a timestamp")
        + minute.minutes()
}

fn by(login: &str, minute: i64, kind: EventKind) -> Event {
    Event {
        subject_type: SubjectType::PullRequest,
        subject_number: 1,
        source_id: format!("{}:{minute}", kind.name()),
        kind,
        occurred_at: at(minute),
        actor: Some(user(login)),
    }
}

/// An event whose actor the test does not depend on.
fn on(minute: i64, kind: EventKind) -> Event {
    by("someone", minute, kind)
}

fn opened(draft: bool) -> EventKind {
    EventKind::Opened {
        title: "a pull request".to_owned(),
        draft,
    }
}

fn commit() -> EventKind {
    EventKind::Commit {
        oid: "65c1e594".to_owned(),
    }
}

fn label(name: &str) -> EventKind {
    EventKind::Labeled {
        name: name.to_owned(),
    }
}

fn asks(name: &str) -> EventKind {
    EventKind::ReviewRequested(Some(user(name)))
}

fn withdraws(name: &str) -> EventKind {
    EventKind::ReviewRequestRemoved(Some(user(name)))
}

fn copilot() -> EventKind {
    EventKind::ReviewRequested(Some(actor("Copilot", ActorType::Bot)))
}

const APPROVED: EventKind = EventKind::Review(ReviewState::Approved);
const COMMENTED: EventKind = EventKind::Review(ReviewState::Commented);
const CHANGES_REQUESTED: EventKind = EventKind::Review(ReviewState::ChangesRequested);

fn logins(names: &[&str]) -> BTreeSet<String> {
    names.iter().map(|&name| name.to_owned()).collect()
}

fn standing(events: &[Event]) -> Standing {
    current(events, &Policy::default(), None)
        .expect("an event")
        .standing
}

/// The state after an opening at minute 0 and `then`, one kind a minute.
fn state_after(then: Vec<EventKind>) -> WorkflowState {
    let mut events = vec![on(0, opened(false))];
    events.extend((1..).zip(then).map(|(minute, kind)| on(minute, kind)));
    standing(&events).state
}

#[test]
fn no_events_is_no_answer() {
    assert!(fold(&[], &Policy::default(), None).is_empty());
    assert_eq!(current(&[], &Policy::default(), None), None);
}

#[test]
fn a_commented_review_creates_no_obligation() {
    assert_eq!(
        state_after(vec![asks("ada"), COMMENTED]),
        WorkflowState::ReviewWait
    );
}

#[test]
fn a_review_requested_from_a_bot_asks_no_person() {
    assert_eq!(
        state_after(vec![copilot(), COMMENTED]),
        WorkflowState::Untriaged
    );
    let draft = [
        on(0, opened(true)),
        on(1, copilot()),
        on(2, EventKind::ReadyForReview),
    ];
    assert_eq!(standing(&draft).state, WorkflowState::Untriaged);
}

#[test]
fn a_person_or_team_asked_beside_a_bot_still_holds_it() {
    let team = EventKind::ReviewRequested(Some(actor("core", ActorType::Team)));
    for asked in [asks("ada"), team] {
        assert_eq!(
            state_after(vec![asked, copilot()]),
            WorkflowState::ReviewWait
        );
    }
}

#[test]
fn a_withdrawn_request_no_longer_holds_it() {
    assert_eq!(
        state_after(vec![asks("ada"), withdraws("ada")]),
        WorkflowState::Untriaged
    );
    assert_eq!(
        state_after(vec![asks("ada"), asks("bob"), withdraws("ada")]),
        WorkflowState::ReviewWait
    );
    assert_eq!(
        state_after(vec![
            EventKind::ConvertToDraft,
            asks("ada"),
            withdraws("ada"),
            EventKind::ReadyForReview,
        ]),
        WorkflowState::Untriaged
    );
    let approved_first = [
        on(0, opened(false)),
        on(1, asks("ada")),
        by("ada", 2, APPROVED),
        on(3, asks("bob")),
        on(4, withdraws("bob")),
    ];
    assert_eq!(standing(&approved_first).state, WorkflowState::Approved);
}

#[test]
fn a_draft_reviewed_before_it_was_ready_waits_on_a_reviewer() {
    let events = [
        on(0, opened(false)),
        on(1, asks("ada")),
        by("ada", 2, APPROVED),
        on(3, EventKind::ConvertToDraft),
        on(4, EventKind::ReadyForReview),
    ];
    assert_eq!(standing(&events).state, WorkflowState::ReviewWait);
}

#[test]
fn merging_beats_closing_on_a_tied_timestamp() {
    for tied in [
        [EventKind::Merged, EventKind::Closed(None)],
        [EventKind::Closed(None), EventKind::Merged],
    ] {
        let [first, second] = tied.map(|kind| on(5, kind));
        let events = [on(0, opened(false)), first, second];
        assert_eq!(standing(&events).state, WorkflowState::Merged);
    }
}

#[test]
fn a_reopened_pull_request_goes_back_to_where_it_stood() {
    let events = [
        on(0, opened(false)),
        on(1, asks("ada")),
        on(2, EventKind::Closed(None)),
        on(3, EventKind::Reopened),
    ];
    let states: Vec<_> = fold(&events, &Policy::default(), None)
        .iter()
        .map(|interval| interval.standing.state)
        .collect();
    assert_eq!(
        states,
        [
            WorkflowState::Untriaged,
            WorkflowState::ReviewWait,
            WorkflowState::Closed,
            WorkflowState::ReviewWait,
        ]
    );
}

#[test]
fn a_review_while_closed_shows_only_after_reopening() {
    let mut events = vec![
        on(0, opened(false)),
        on(1, EventKind::Closed(None)),
        on(2, CHANGES_REQUESTED),
    ];
    let now = current(&events, &Policy::default(), None).expect("an event");
    assert_eq!(now.standing.state, WorkflowState::Closed);
    assert_eq!(now.start, at(1));

    events.push(on(3, EventKind::Reopened));
    assert_eq!(standing(&events).state, WorkflowState::ChangesRequested);
}

#[test]
fn a_push_after_approval_returns_it_to_a_reviewer() {
    for push in [commit(), EventKind::ForcePushed] {
        assert_eq!(
            state_after(vec![APPROVED, push]),
            WorkflowState::ReReviewWait
        );
    }
}

#[test]
fn a_rule_says_who_holds_an_untriaged_pull_request() {
    let policy = Policy {
        unrequested_open: Holder::Reviewer,
        bots_unrequested_open: Holder::Nobody,
        bot_logins: logins(&["k8s-triage-robot"]),
    };
    for (author, blocked_on) in [
        (user("ada"), BlockedOn::Reviewer),
        (actor("dependabot[bot]", ActorType::Bot), BlockedOn::Nobody),
        (user("k8s-triage-robot"), BlockedOn::Nobody),
    ] {
        let mut opening = on(0, opened(false));
        opening.actor = Some(author);
        let ruled = current(&[opening], &policy, None).expect("an event");
        let expected = Standing {
            state: WorkflowState::Untriaged,
            blocked_on,
            derivation: Derivation::Policy,
        };
        assert_eq!(ruled.standing, expected);
    }
}

#[test]
fn an_approval_counts_from_a_maintainer_or_a_requested_reviewer() {
    let grace = logins(&["grace"]);
    for (reviewer, asked, maintainers, state) in [
        ("grace", false, Some(&grace), WorkflowState::Approved),
        ("passerby", false, Some(&grace), WorkflowState::Untriaged),
        ("passerby", true, Some(&grace), WorkflowState::Approved),
        ("passerby", false, None, WorkflowState::Approved),
    ] {
        let mut events = vec![on(0, opened(false))];
        if asked {
            events.push(on(1, asks(reviewer)));
        }
        events.push(by(reviewer, 2, APPROVED));
        let now = current(&events, &Policy::default(), maintainers).expect("an event");
        assert_eq!(now.standing.state, state, "{reviewer}, asked: {asked}");
    }
}

#[test]
fn a_requested_reviewer_can_approve_again_after_new_commits() {
    let events = [
        on(0, opened(false)),
        on(1, asks("passerby")),
        by("passerby", 2, APPROVED),
        on(3, commit()),
        by("passerby", 4, APPROVED),
    ];
    let now = current(&events, &Policy::default(), Some(&logins(&["grace"])));
    assert_eq!(
        now.expect("an event").standing.state,
        WorkflowState::Approved
    );
}

#[test]
fn only_a_maintainers_comment_or_review_is_a_reply() {
    // ada opened the pull request and is a maintainer, so her comment checks that
    // an author's own comment is not a reply.
    let maintainers = logins(&["ada", "grace"]);
    for event in [
        by("grace", 1, label("bug")),
        by("grace", 1, EventKind::Assigned(user("ada"))),
        by("grace", 1, EventKind::ForcePushed),
        by("passerby", 1, EventKind::Comment),
        by("ada", 1, EventKind::Comment),
    ] {
        let events = [by("ada", 0, opened(false)), event];
        assert_eq!(last_reply(&events, &maintainers), None);
    }
}

#[test]
fn the_latest_reply_is_the_one_kept() {
    for kind in [EventKind::Comment, COMMENTED] {
        let events = [
            by("ada", 0, opened(false)),
            by("grace", 1, EventKind::Comment),
            by("ada", 2, EventKind::Comment),
            by("linus", 3, kind),
        ];
        let latest = Reply {
            by: "linus",
            at: at(3),
            author_active_at: None,
        };
        assert_eq!(
            last_reply(&events, &logins(&["grace", "linus"])),
            Some(latest)
        );
    }
}

#[test]
fn the_authors_activity_after_a_reply_is_dated() {
    let mut unattributed = on(2, commit());
    unattributed.actor = None;
    for (event, counts) in [
        (by("ada", 2, EventKind::Comment), true),
        (by("ada", 2, EventKind::ForcePushed), true),
        (unattributed, true),
        (by("grace", 2, EventKind::ForcePushed), false),
        (by("passerby", 2, EventKind::Comment), false),
        (by("ada", 2, label("bug")), false),
    ] {
        let events = [
            by("ada", 0, opened(false)),
            by("grace", 1, EventKind::Comment),
            event,
            by("ada", 5, EventKind::Comment),
        ];
        let reply = last_reply(&events, &logins(&["grace"])).expect("a reply");
        let active = if counts { at(2) } else { at(5) };
        assert_eq!(reply.author_active_at, Some(active), "{:?}", events[2]);
    }
}

#[test]
fn the_title_and_labels_are_the_current_ones() {
    let events = [
        on(0, opened(false)),
        on(1, label("bug")),
        on(2, label("urgent")),
        on(
            3,
            EventKind::Unlabeled {
                name: "bug".to_owned(),
            },
        ),
        on(
            4,
            EventKind::Renamed {
                before: "a pull request".to_owned(),
                after: "a better title".to_owned(),
            },
        ),
    ];
    let about = summarise(&events, &Policy::default());
    assert_eq!(about.title, Some("a better title"));
    assert_eq!(about.labels, ["urgent"]);
}
