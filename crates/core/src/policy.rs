//! Per-repository rules that say who holds a pull request nobody was asked to
//! review.
//!
//! An open, non-draft pull request with no review request, approval or request
//! for changes has no holder in its events. A repository's rules in
//! `steward.toml` can name one:
//!
//! ```toml
//! ["precogly/precogly".review]
//! unrequested_open = "reviewer"
//!
//! ["precogly/precogly".bots]
//! unrequested_open = "nobody"
//! logins = ["k8s-triage-robot"]
//! ```
//!
//! # Trade-offs
//!
//! serde also reads an array as a table, by position, so `review = ["nobody"]`
//! sets the first rule of the section. Refusing that takes a hand-written
//! `Deserialize` impl, which this module does not have. serde also reads the
//! table in `unrequested_open = { nobody = {} }` as `"nobody"`.
//! `#[serde(try_from = "String")]` on `Holder` would refuse that table. Neither
//! shape is in the documented format.

use alloc::collections::{BTreeMap, BTreeSet};
use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use serde::Deserialize;

use crate::model::{Actor, ActorType};

/// Who a rule says holds a pull request that nobody was asked to review.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Holder {
    /// The repository's reviewers, none of them by name.
    Reviewer,
    /// Nobody, because the maintainer decided so. For example, dependabot's
    /// updates wait until the maintainer takes a batch of them, so no reviewer
    /// owes one a review.
    Nobody,
    /// No rule was written.
    #[default]
    Unknown,
}

/// One repository's rules.
///
/// The default has none, so it adds nothing to what the events say.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Policy {
    /// `[review] unrequested_open`
    pub unrequested_open: Holder,
    /// `[bots] unrequested_open`, for a pull request a bot opened. The review
    /// rule does not apply to one, because it would say that a person owes
    /// dependabot a review.
    pub bots_unrequested_open: Holder,
    /// `[bots] logins`, in lower case: bots that GitHub says are users.
    pub bot_logins: BTreeSet<String>,
}

impl Policy {
    /// Whether an account is a bot, by GitHub's type or by `[bots] logins`.
    #[must_use]
    pub fn is_bot(&self, actor: &Actor) -> bool {
        actor.kind == ActorType::Bot || self.bot_logins.contains(&actor.name.to_lowercase())
    }
}

/// A rule file that cannot be applied.
#[derive(Debug, thiserror::Error)]
pub enum PolicyError {
    /// Invalid TOML, a repository not written as `owner/name`, a section or
    /// setting that does not exist, or a value its setting does not take.
    #[error(transparent)]
    Invalid(#[from] toml::de::Error),
    #[error("{0:?} appears twice, differing only in case")]
    Duplicate(String),
}

// The file as written. A misspelled setting is an error, because skipping it
// would leave its rule unapplied with no sign of why.

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Sections {
    review: Review,
    bots: Bots,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Review {
    unrequested_open: Holder,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Bots {
    unrequested_open: Holder,
    logins: Vec<String>,
}

#[derive(PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(try_from = "String")]
struct Repository(String);

impl TryFrom<String> for Repository {
    type Error = String;

    fn try_from(name: String) -> Result<Self, String> {
        if name.matches('/').count() == 1 {
            return Ok(Self(name));
        }
        Err(format!(
            "{name:?} is not a repository. Write a section as \
             [\"owner/name\".review], quotes included"
        ))
    }
}

/// Reads every repository's rules, keyed by `owner/name` in lower case.
///
/// GitHub ignores case in a repository's name, so the file may too.
///
/// # Errors
///
/// [`PolicyError::Invalid`] for text that is not a rule file, and
/// [`PolicyError::Duplicate`] for a repository named twice in different case.
pub fn parse(text: &str) -> Result<BTreeMap<String, Policy>, PolicyError> {
    let file: BTreeMap<Repository, Sections> = toml::from_str(text)?;
    let mut policies = BTreeMap::new();
    for (Repository(name), Sections { review, bots }) in file {
        let policy = Policy {
            unrequested_open: review.unrequested_open,
            bots_unrequested_open: bots.unrequested_open,
            bot_logins: bots
                .logins
                .iter()
                .map(|login| login.to_lowercase())
                .collect(),
        };
        if policies.insert(name.to_lowercase(), policy).is_some() {
            return Err(PolicyError::Duplicate(name));
        }
    }
    Ok(policies)
}
