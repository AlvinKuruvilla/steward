//! Reads what people wrote on a pull request.
//!
//! It is read when a pull request is opened, and not stored. The log holds what
//! happened, which never changes, but a comment can be edited or deleted, and so can the
//! title and state of an issue that mentions the pull request.

use std::collections::{BTreeMap, HashMap};

use futures_util::{TryStreamExt, try_join};
use jiff::Timestamp;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use steward_core::model::SubjectType;

use super::normalize::{cross_reference_id, opened_id};
use super::{Error, GitHub, PAGE, Request, read};

/// How many accounts left each reaction, by GitHub's name for it (`+1`, `heart`).
/// Reactions nobody left are absent.
type Reactions = BTreeMap<String, u64>;

/// A pull request's texts and mentions, each keyed by its event's `source_id`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Conversation {
    pub texts: BTreeMap<String, Text>,
    pub references: BTreeMap<String, Reference>,
}

/// What a person wrote in a description, a comment or a review.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Text {
    pub html: String,
    pub url: String,
    /// Always empty for a review, because GitHub's timeline sends none for one.
    pub reactions: Reactions,
    pub notes: Vec<Note>,
}

/// A review comment on one line of the diff.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Note {
    pub path: String,
    /// `None` once new commits have changed the line it was written on.
    pub line: Option<u64>,
    pub html: String,
    pub url: String,
    pub reactions: Reactions,
}

/// The issue or pull request a mention was made in, as it is now.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Reference {
    /// `owner/name`, which can differ from the repository being read.
    pub repository: String,
    pub number: u64,
    pub title: String,
    pub url: String,
    pub is_pull_request: bool,
    /// `open`, `draft`, `merged` or `closed` for a pull request. `open`, `completed`,
    /// `not_planned` or `duplicate` for an issue.
    pub state: String,
}

impl GitHub {
    /// A pull request's text, and the issues and pull requests that mention it.
    ///
    /// Empty descriptions are left out, and so are reviews with neither text nor notes.
    ///
    /// # Errors
    ///
    /// If GitHub does not answer, or refuses a request.
    pub async fn conversation(
        &self,
        owner: &str,
        name: &str,
        number: u64,
    ) -> Result<Conversation, Error> {
        let repository = format!("/repos/{owner}/{name}");
        let issue = format!("{repository}/issues/{number}");
        let timeline = format!("{issue}/timeline?per_page={PAGE}");
        let comments = format!("{repository}/pulls/{number}/comments?per_page={PAGE}");
        let (description, items, comments): (_, Vec<Value>, Vec<DiffComment>) = try_join!(
            async {
                let answer = self.send(Request::GetHtml(&issue)).await?;
                read::<Written>(&issue, &answer.body)
            },
            self.pages_with(|url| Request::GetHtml(url), timeline.clone())
                .try_collect(),
            self.pages_with(|url| Request::GetHtml(url), comments)
                .try_collect(),
        )?;

        let mut notes: HashMap<u64, Vec<Note>> = HashMap::new();
        for comment in comments {
            // GitHub's schema allows a comment without a review.
            let Some(review) = comment.pull_request_review_id else {
                continue;
            };
            notes.entry(review).or_default().push(Note {
                path: comment.path,
                line: comment.line,
                html: comment.written.body_html.unwrap_or_default(),
                url: comment.written.html_url,
                reactions: left(comment.written.reactions),
            });
        }

        let mut conversation = Conversation::default();
        if description.body_html.as_deref().unwrap_or_default() != "" {
            conversation
                .texts
                .insert(opened_id(number), description.with(Vec::new()));
        }
        for item in items {
            let unreadable = |source| Error::Unreadable {
                url: timeline.clone(),
                source,
            };
            match item["event"].as_str() {
                Some("cross-referenced") => {
                    let mention = Mention::deserialize(item).map_err(unreadable)?;
                    let source = mention.source.issue;
                    let source_type = match source.pull_request {
                        Some(_) => SubjectType::PullRequest,
                        None => SubjectType::Issue,
                    };
                    let id =
                        cross_reference_id(number, source_type, source.number, mention.created_at);
                    conversation.references.insert(id, source.into());
                }
                // Kept even if it renders to nothing, so that a comment missing from the
                // answer is one GitHub no longer has.
                Some("commented") => {
                    let comment = Entry::deserialize(item).map_err(unreadable)?;
                    let text = comment.written.with(Vec::new());
                    conversation.texts.insert(comment.node_id, text);
                }
                Some("reviewed") => {
                    let review = Entry::deserialize(item).map_err(unreadable)?;
                    let text = review
                        .written
                        .with(notes.remove(&review.id).unwrap_or_default());
                    if !text.html.is_empty() || !text.notes.is_empty() {
                        conversation.texts.insert(review.node_id, text);
                    }
                }
                _ => {}
            }
        }
        Ok(conversation)
    }
}

/// The fields that a description, a comment and a review have in common.
#[derive(Deserialize)]
struct Written {
    body_html: Option<String>,
    html_url: String,
    /// The counts, with a total and a URL beside them.
    reactions: Option<BTreeMap<String, Value>>,
}

impl Written {
    fn with(self, notes: Vec<Note>) -> Text {
        Text {
            html: self.body_html.unwrap_or_default(),
            url: self.html_url,
            reactions: left(self.reactions),
            notes,
        }
    }
}

fn left(counts: Option<BTreeMap<String, Value>>) -> Reactions {
    counts
        .into_iter()
        .flatten()
        .filter(|(name, _)| name != "total_count")
        .filter_map(|(name, count)| Some((name, count.as_u64().filter(|&count| count > 0)?)))
        .collect()
}

#[derive(Deserialize)]
struct DiffComment {
    #[serde(flatten)]
    written: Written,
    pull_request_review_id: Option<u64>,
    path: String,
    line: Option<u64>,
}

/// A comment or a review in the timeline.
#[derive(Deserialize)]
struct Entry {
    #[serde(flatten)]
    written: Written,
    id: u64,
    node_id: String,
}

#[derive(Deserialize)]
struct Mention {
    created_at: Timestamp,
    source: Source,
}

#[derive(Deserialize)]
struct Source {
    issue: SourceIssue,
}

#[derive(Deserialize)]
struct SourceIssue {
    number: u64,
    title: String,
    html_url: String,
    state: String,
    state_reason: Option<String>,
    draft: Option<bool>,
    repository: SourceRepository,
    pull_request: Option<SourcePull>,
}

#[derive(Deserialize)]
struct SourceRepository {
    full_name: String,
}

#[derive(Deserialize)]
struct SourcePull {
    merged_at: Option<Timestamp>,
}

impl From<SourceIssue> for Reference {
    fn from(source: SourceIssue) -> Self {
        let state = match &source.pull_request {
            Some(pull) if pull.merged_at.is_some() => "merged".to_owned(),
            Some(_) if source.state == "open" && source.draft == Some(true) => "draft".to_owned(),
            // Issues closed before GitHub had reasons carry none. GitHub shows those as
            // completed.
            None if source.state == "closed" => source
                .state_reason
                .unwrap_or_else(|| "completed".to_owned()),
            _ => source.state,
        };
        Self {
            repository: source.repository.full_name,
            number: source.number,
            title: source.title,
            url: source.html_url,
            is_pull_request: source.pull_request.is_some(),
            state,
        }
    }
}
