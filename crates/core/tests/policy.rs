//! Tests which rule files are read, what they hold, and what the errors name.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use steward_core::model::{Actor, ActorType};
use steward_core::policy::{Holder, Policy, parse};

/// Rule files, and the policies Python reads from each.
/// `tests/test_shared_policy.py` checks Python against the same file.
const CASES: &str = include_str!("../../../tests/data/policy_cases.json");

#[derive(Deserialize)]
struct Case {
    case: String,
    text: String,
    /// `None` if the file is refused.
    policies: Option<BTreeMap<String, Expected>>,
}

#[derive(Deserialize)]
struct Expected {
    unrequested_open: Holder,
    bots_unrequested_open: Holder,
    bot_logins: BTreeSet<String>,
}

#[test]
fn a_rule_file_reads_as_the_shared_case() {
    let cases: Vec<Case> = serde_json::from_str(CASES).expect("the cases");
    assert!(!cases.is_empty());
    for Case {
        case,
        text,
        policies,
    } in cases
    {
        let expected = policies.map(|policies| {
            policies
                .into_iter()
                .map(|(name, rules)| {
                    let policy = Policy {
                        unrequested_open: rules.unrequested_open,
                        bots_unrequested_open: rules.bots_unrequested_open,
                        bot_logins: rules.bot_logins,
                    };
                    (name, policy)
                })
                .collect()
        });
        assert_eq!(parse(&text).ok(), expected, "{case}");
    }
}

#[test]
fn an_error_names_what_to_change() {
    for (text, named) in [
        ("[review]", "\"review\" is not a repository"),
        (
            "[\"a/b\".reviews]",
            "`reviews`, expected `review` or `bots`",
        ),
        (
            "[\"a/b\".review]\nunrequested_open = \"me\"",
            "line 2, column 20",
        ),
        ("[\"a/b\".bots]\n[\"A/b\".bots]", "\"a/b\" appears twice"),
    ] {
        let message = parse(text).expect_err("should be refused").to_string();
        assert!(message.contains(named), "{message}");
    }
}

#[test]
fn a_bot_is_known_by_type_or_by_name() {
    let policy = Policy {
        bot_logins: BTreeSet::from(["k8s-triage-robot".to_owned()]),
        ..Policy::default()
    };
    let is_bot = |name: &str, kind| {
        policy.is_bot(&Actor {
            name: name.to_owned(),
            kind,
        })
    };
    assert!(is_bot("dependabot[bot]", ActorType::Bot));
    assert!(is_bot("K8s-triage-robot", ActorType::User));
    assert!(!is_bot("ada", ActorType::User));
}
