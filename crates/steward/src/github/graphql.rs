//! The reads that use GitHub's GraphQL API, with the answers they expect.

use jiff::Timestamp;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use steward_core::holds::{Reaction, Tag};

use super::{Error, GitHub, PAGE, Request, read};

pub(super) const GRAPHQL: &str = "/graphql";

const TAGS: &str = include_str!("../../../../queries/tags.graphql");
const REACTIONS: &str = include_str!("../../../../queries/reactions.graphql");

impl GitHub {
    /// Every tag in the repository that has a date.
    ///
    /// Read through GraphQL, because REST lists tags without dates and would need
    /// another request for each one.
    ///
    /// # Errors
    ///
    /// If GitHub does not answer, or sends no list. A missing list is not read as no
    /// tags, because the caller would then delete the ones it has stored.
    pub async fn tags(&self, owner: &str, name: &str) -> Result<Vec<Tag>, Error> {
        let mut tags = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let variables = json!({"owner": owner, "repo": name, "page": PAGE, "cursor": cursor});
            let data: TagsData = self.query(TAGS, variables).await?;
            let page = data.repository.and_then(|repository| repository.refs);
            let Some(TagsPage {
                page_info,
                nodes: Some(nodes),
            }) = page
            else {
                return Err(missing("tag list", owner, name));
            };
            tags.extend(nodes.into_iter().flatten().filter_map(|node| {
                let target = node.target?;
                let tagged_at = target.tagger.and_then(|tagger| tagger.date);
                Some(Tag {
                    name: node.name,
                    dated_at: target.committed_date.or(tagged_at)?,
                })
            }));
            if !page_info.has_next_page {
                return Ok(tags);
            }
            cursor = page_info.end_cursor;
        }
    }

    /// The newest reactions on a pull request's description, comments and reviews.
    ///
    /// `queries/reactions.graphql` sets how many of each are read. A reaction whose
    /// account was deleted is left out.
    ///
    /// # Errors
    ///
    /// If GitHub does not answer, or has no such pull request.
    pub async fn reactions(
        &self,
        owner: &str,
        name: &str,
        number: u64,
    ) -> Result<Vec<Reaction>, Error> {
        let variables = json!({"owner": owner, "repo": name, "number": number});
        let data: ReactionsData = self.query(REACTIONS, variables).await?;
        let pull = data
            .repository
            .and_then(|repository| repository.pull_request)
            .ok_or_else(|| missing(format!("pull request #{number}"), owner, name))?;

        let mut left: Vec<Left> = pull.reactions.into_iter().collect();
        for comment in pull.comments.into_iter() {
            left.extend(comment.reactions.into_iter());
        }
        for review in pull.reviews.into_iter().flat_map(Nodes::into_iter) {
            left.extend(review.reactions.into_iter());
            for note in review.comments.into_iter().flat_map(Nodes::into_iter) {
                left.extend(note.reactions.into_iter());
            }
        }
        Ok(left
            .into_iter()
            .filter_map(|reaction| {
                Some(Reaction {
                    node_id: reaction.id,
                    login: reaction.user?.login,
                    content: reaction.content,
                    at: reaction.created_at,
                })
            })
            .collect())
    }

    async fn query<T: DeserializeOwned>(&self, query: &str, variables: Value) -> Result<T, Error> {
        let body = json!({"query": query, "variables": variables});
        let answer = self.send(Request::Query(&body)).await?;
        let errors = query_errors(&answer.body);
        if !errors.is_empty() {
            let messages: Vec<String> = errors.into_iter().map(|error| error.message).collect();
            return Err(Error::Query(messages.join("; ")));
        }
        let reply: Reply<T> = read(GRAPHQL, &answer.body)?;
        Ok(reply.data)
    }
}

#[derive(Deserialize)]
struct Reply<T> {
    data: T,
}

#[derive(Deserialize)]
struct Failure {
    errors: Option<Vec<QueryError>>,
}

#[derive(Deserialize)]
pub(super) struct QueryError {
    #[serde(rename = "type")]
    pub(super) kind: Option<String>,
    message: String,
}

/// The errors in a GraphQL answer. Empty for any other answer.
pub(super) fn query_errors(body: &str) -> Vec<QueryError> {
    serde_json::from_str::<Failure>(body)
        .ok()
        .and_then(|reply| reply.errors)
        .unwrap_or_default()
}

fn missing(what: impl Into<String>, owner: &str, name: &str) -> Error {
    Error::Missing {
        what: what.into(),
        owner: owner.to_owned(),
        name: name.to_owned(),
    }
}

// The answer to `queries/tags.graphql`.

#[derive(Deserialize)]
struct TagsData {
    repository: Option<TagsRepository>,
}

#[derive(Deserialize)]
struct TagsRepository {
    refs: Option<TagsPage>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TagsPage {
    page_info: PageInfo,
    nodes: Option<Vec<Option<Ref>>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PageInfo {
    has_next_page: bool,
    end_cursor: Option<String>,
}

#[derive(Deserialize)]
struct Ref {
    name: String,
    target: Option<Target>,
}

/// A commit, an annotated tag, or neither if both fields are missing.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Target {
    committed_date: Option<Timestamp>,
    tagger: Option<Tagger>,
}

#[derive(Deserialize)]
struct Tagger {
    date: Option<Timestamp>,
}

// The answer to `queries/reactions.graphql`.

#[derive(Deserialize)]
struct ReactionsData {
    repository: Option<ReactionsRepository>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReactionsRepository {
    pull_request: Option<Conversation>,
}

#[derive(Deserialize)]
struct Conversation {
    reactions: Nodes<Left>,
    comments: Nodes<Text>,
    reviews: Option<Nodes<Text>>,
}

/// A comment, or a review with its comments on the diff.
#[derive(Deserialize)]
struct Text {
    reactions: Nodes<Left>,
    comments: Option<Nodes<Text>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Left {
    id: String,
    content: String,
    created_at: Timestamp,
    user: Option<Account>,
}

#[derive(Deserialize)]
struct Account {
    login: String,
}

/// GraphQL's lists. Both the list and each entry can be null.
#[derive(Deserialize)]
struct Nodes<T> {
    nodes: Option<Vec<Option<T>>>,
}

impl<T> Nodes<T> {
    fn into_iter(self) -> impl Iterator<Item = T> {
        self.nodes.into_iter().flatten().flatten()
    }
}
