//! Reads a repository from GitHub's API.

mod graphql;
pub mod normalize;

use std::collections::BTreeSet;
use std::time::Duration;

use futures_util::{Stream, TryStreamExt, stream};
use http::{HeaderMap, StatusCode, header};
use jiff::Timestamp;
use octocrab::Octocrab;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use steward_core::model::Event;

use graphql::{GRAPHQL, query_errors};
use normalize::{NormalizeError, PullRequest};

/// How many results to ask for at once. 100 is GitHub's maximum.
const PAGE: u8 = 100;

/// How many timelines are read at once.
///
/// GitHub allows 900 points a minute and a read costs one, so 15 requests a second. At
/// about half a second for each request, seven at once would reach that. Five stays
/// under it.
const IN_FLIGHT: usize = 5;

/// The longest silence allowed on a connection.
///
/// `octocrab` sets no limit, so a sync would hang on a connection that died without
/// closing, as one can when the computer sleeps. GitHub ends a request itself
/// [after 10 seconds][limit].
///
/// [limit]: https://docs.github.com/en/rest/using-the-rest-api/troubleshooting-the-rest-api
const SILENCE: Duration = Duration::from_secs(30);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot set up the connection to GitHub: {0}")]
    Client(#[source] octocrab::Error),
    #[error("no complete answer from GitHub for {url}: {source}")]
    Connection {
        url: String,
        source: octocrab::Error,
    },
    #[error("GitHub answered {status} for {url}: {message}")]
    Refused {
        url: String,
        status: StatusCode,
        message: String,
    },
    #[error("cannot read GitHub's answer for {url}: {source}")]
    Unreadable {
        url: String,
        source: serde_json::Error,
    },
    #[error("GitHub refused a GraphQL query: {0}")]
    Query(String),
    #[error("GitHub sent no {what} for {owner}/{name}")]
    Missing {
        what: String,
        owner: String,
        name: String,
    },
    #[error(transparent)]
    Normalize(#[from] NormalizeError),
}

/// A connection to GitHub, signed in with a token.
#[derive(Clone, Debug)]
pub struct GitHub {
    client: Octocrab,
}

/// What a sync needs to know about a repository before it reads the history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Repository {
    pub node_id: String,
    /// Whether the token's account can push. GitHub shows the collaborators only to an
    /// account that can.
    pub can_push: bool,
}

impl GitHub {
    /// Must be called inside a Tokio runtime.
    ///
    /// # Errors
    ///
    /// If the HTTP client cannot be built.
    pub fn new(token: impl Into<String>) -> Result<Self, Error> {
        Self::at("https://api.github.com", token)
    }

    /// [`GitHub::new`] for an API at another address, such as a test's.
    ///
    /// # Errors
    ///
    /// If `address` is not a URL, or the HTTP client cannot be built.
    pub fn at(address: &str, token: impl Into<String>) -> Result<Self, Error> {
        let client = Octocrab::builder()
            .base_uri(address)
            .map_err(Error::Client)?
            .personal_token(token.into())
            .set_connect_timeout(Some(SILENCE))
            .set_read_timeout(Some(SILENCE))
            .set_write_timeout(Some(SILENCE))
            .build()
            .map_err(Error::Client)?;
        Ok(Self { client })
    }

    /// # Errors
    ///
    /// If GitHub does not answer, or refuses the request.
    pub async fn repository(&self, owner: &str, name: &str) -> Result<Repository, Error> {
        let url = format!("/repos/{owner}/{name}");
        let answer = self.send(Request::Get(&url)).await?;
        let RepositoryAnswer {
            node_id,
            permissions,
        } = read(&url, &answer.body)?;
        Ok(Repository {
            node_id,
            can_push: permissions.is_some_and(|permissions| permissions.push),
        })
    }

    /// Every event in the repository's pull requests, one pull request at a time.
    ///
    /// The caller can write each item as it arrives, so the whole history is never in
    /// memory. An error from one pull request does not end the stream, so the caller has
    /// to stop at it.
    pub fn events(&self, owner: &str, name: &str) -> impl Stream<Item = Result<Vec<Event>, Error>> {
        self.pull_requests(owner, name)
            .map_ok(move |pull| async move {
                let timeline = self.timeline(owner, name, pull.number).await?;
                Ok(normalize::events(&pull, timeline)?)
            })
            .try_buffered(IN_FLIGHT)
    }

    /// Every pull request, open or closed.
    pub fn pull_requests(
        &self,
        owner: &str,
        name: &str,
    ) -> impl Stream<Item = Result<PullRequest, Error>> {
        self.pages(format!(
            "/repos/{owner}/{name}/pulls?state=all&per_page={PAGE}"
        ))
    }

    async fn timeline(&self, owner: &str, name: &str, number: u64) -> Result<Vec<Value>, Error> {
        self.pages(format!(
            "/repos/{owner}/{name}/issues/{number}/timeline?per_page={PAGE}"
        ))
        .try_collect()
        .await
    }

    /// The logins of everyone who can push to the repository.
    ///
    /// # Errors
    ///
    /// If GitHub does not answer, or the token's own account cannot push.
    pub async fn maintainers(&self, owner: &str, name: &str) -> Result<BTreeSet<String>, Error> {
        self.pages(format!(
            "/repos/{owner}/{name}/collaborators?per_page={PAGE}"
        ))
        .try_filter_map(async |person: Collaborator| {
            Ok(person.permissions.push.then_some(person.login))
        })
        .try_collect()
        .await
    }

    /// Every item of a REST list, which GitHub sends in pages.
    fn pages<T: DeserializeOwned>(&self, first: String) -> impl Stream<Item = Result<T, Error>> {
        stream::try_unfold(Some(first), move |url| async move {
            let Some(url) = url else { return Ok(None) };
            let answer = self.send(Request::Get(&url)).await?;
            let items: Vec<T> = read(&url, &answer.body)?;
            let items = stream::iter(items.into_iter().map(Ok));
            Ok::<_, Error>(Some((items, next_page(&answer.headers))))
        })
        .try_flatten()
    }

    /// Sends a request, and repeats it for as long as [`wait`] returns a pause.
    ///
    /// Sending one twice is safe, because Steward only reads. `octocrab` can retry too.
    /// It does not wait before it repeats a lost request, and it does not repeat one
    /// whose answer was cut off.
    async fn send(&self, request: Request<'_>) -> Result<Answer, Error> {
        let mut retries = 0;
        loop {
            let outcome = self.attempt(request).await;
            if let Some(pause) = wait(&outcome, retries, Timestamp::now()) {
                tokio::time::sleep(pause).await;
                retries += 1;
                continue;
            }
            let url = request.url().to_owned();
            let answer = outcome.map_err(|source| Error::Connection {
                url: url.clone(),
                source,
            })?;
            if answer.status.is_success() {
                return Ok(answer);
            }
            return Err(Error::Refused {
                url,
                status: answer.status,
                message: refusal(&answer.body),
            });
        }
    }

    async fn attempt(&self, request: Request<'_>) -> Result<Answer, octocrab::Error> {
        let response = match request {
            Request::Get(url) => self.client._get(url).await?,
            Request::Query(body) => self.client._post(GRAPHQL, Some(body)).await?,
        };
        let status = response.status();
        let headers = response.headers().clone();
        Ok(Answer {
            status,
            headers,
            body: self.client.body_to_string(response).await?,
        })
    }
}

#[derive(Clone, Copy)]
enum Request<'a> {
    Get(&'a str),
    Query(&'a Value),
}

impl<'a> Request<'a> {
    fn url(self) -> &'a str {
        match self {
            Self::Get(url) => url,
            Self::Query(_) => GRAPHQL,
        }
    }
}

struct Answer {
    status: StatusCode,
    headers: HeaderMap,
    body: String,
}

#[derive(Deserialize)]
struct RepositoryAnswer {
    node_id: String,
    permissions: Option<Permissions>,
}

#[derive(Deserialize)]
struct Collaborator {
    login: String,
    // Read instead of `role_name`, because an organisation can name roles of
    // its own. `push` is true for every role that includes it.
    permissions: Permissions,
}

#[derive(Deserialize)]
struct Permissions {
    push: bool,
}

/// How long to wait before repeating a request, or `None` to take the outcome as it is.
///
/// | outcome | repeats | wait |
/// |---|---|---|
/// | over a rate limit | 1 | as long as GitHub says |
/// | no complete answer | 3 | 1, 4, then 9 seconds |
/// | 5xx | 3 | 1, 4, then 9 seconds |
/// | any other | 0 | |
///
/// `retries` counts the repeats so far, whatever they were for.
fn wait(
    outcome: &Result<Answer, octocrab::Error>,
    retries: u32,
    now: Timestamp,
) -> Option<Duration> {
    let failed = match outcome {
        Ok(answer) => {
            if let Some(pause) = rate_limit(answer, now) {
                return (retries < 1).then_some(pause);
            }
            answer.status.is_server_error()
        }
        // The other kinds of error come before anything is sent, such as for a URL that
        // is not valid.
        Err(error) => matches!(
            error,
            octocrab::Error::Service { .. } | octocrab::Error::Hyper { .. }
        ),
    };
    (failed && retries < 3).then(|| Duration::from_secs(u64::from(retries + 1).pow(2)))
}

/// How long GitHub asks to wait, if it refused a request for going over a [rate limit].
///
/// GitHub also answers 403 to a request that is not allowed. Only the headers tell the
/// two apart. A GraphQL query over the limit is answered with 200 and an error in the
/// body.
///
/// [rate limit]: https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api#exceeding-the-rate-limit
fn rate_limit(answer: &Answer, now: Timestamp) -> Option<Duration> {
    let number = |name: &str| -> Option<i64> {
        answer.headers.get(name)?.to_str().ok()?.trim().parse().ok()
    };
    let refused = matches!(
        answer.status,
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS
    );
    let limited = if refused {
        answer.headers.contains_key("retry-after") || number("x-ratelimit-remaining") == Some(0)
    } else {
        query_errors(&answer.body)
            .iter()
            .any(|error| matches!(error.kind.as_deref(), Some("RATE_LIMIT" | "RATE_LIMITED")))
    };
    if !limited {
        return None;
    }
    let seconds = number("retry-after")
        .or_else(|| Some(number("x-ratelimit-reset")? - now.as_second()))
        // GitHub says to wait at least a minute if it gives no time.
        .unwrap_or(60);
    Some(Duration::from_secs(seconds.try_into().unwrap_or(0)))
}

#[derive(Deserialize)]
struct Refusal {
    message: String,
}

/// Why GitHub refused a request, in its own words if it gave any.
fn refusal(body: &str) -> String {
    serde_json::from_str::<Refusal>(body)
        .map_or_else(|_| "no reason given".to_owned(), |reply| reply.message)
}

fn read<T: DeserializeOwned>(url: &str, body: &str) -> Result<T, Error> {
    serde_json::from_str(body).map_err(|source| Error::Unreadable {
        url: url.to_owned(),
        source,
    })
}

/// The URL of the page after this one, from a header such as
/// `<https://api.github.com/…?page=2>; rel="next", <…>; rel="last"`.
fn next_page(headers: &HeaderMap) -> Option<String> {
    let links = headers.get(header::LINK)?.to_str().ok()?;
    links.split(',').find_map(|link| {
        let (url, relation) = link.trim().strip_prefix('<')?.split_once('>')?;
        relation.contains("rel=\"next\"").then(|| url.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use http::{HeaderName, HeaderValue};

    use super::*;

    fn answer(status: u16, headers: &[(&'static str, &'static str)], body: &str) -> Answer {
        Answer {
            status: StatusCode::from_u16(status).expect("a status"),
            headers: headers
                .iter()
                .map(|(name, value)| {
                    (
                        HeaderName::from_static(name),
                        HeaderValue::from_static(value),
                    )
                })
                .collect(),
            body: body.to_owned(),
        }
    }

    /// The seconds waited before each repeat of a request that always ends this way.
    fn waits(outcome: &Result<Answer, octocrab::Error>) -> Vec<u64> {
        let now = Timestamp::from_second(1000).expect("a time");
        (0..)
            .map_while(|retries| wait(outcome, retries, now))
            .map(|pause| pause.as_secs())
            .collect()
    }

    #[test]
    fn each_answer_is_repeated_as_the_table_says() {
        let limited = r#"{"data": null, "errors": [{"type": "RATE_LIMITED", "message": "m"}]}"#;
        let failed = r#"{"data": null, "errors": [{"type": "NOT_FOUND", "message": "m"}]}"#;
        let spent = ("x-ratelimit-remaining", "0");
        let left = ("x-ratelimit-remaining", "9");
        for (answer, expected) in [
            (answer(200, &[], "[]"), vec![]),
            (answer(404, &[], "{}"), vec![]),
            (answer(500, &[], ""), vec![1, 4, 9]),
            (answer(502, &[], ""), vec![1, 4, 9]),
            // Not allowed, which waiting does not change.
            (answer(403, &[left], "{}"), vec![]),
            (answer(403, &[("retry-after", "7")], "{}"), vec![7]),
            (answer(429, &[("retry-after", "7")], "{}"), vec![7]),
            (
                answer(403, &[spent, ("x-ratelimit-reset", "1042")], "{}"),
                vec![42],
            ),
            // The limit was reset while the answer was on its way.
            (
                answer(403, &[spent, ("x-ratelimit-reset", "990")], "{}"),
                vec![0],
            ),
            (answer(403, &[spent], "{}"), vec![60]),
            (
                answer(200, &[("x-ratelimit-reset", "1042")], limited),
                vec![42],
            ),
            (answer(200, &[], failed), vec![]),
        ] {
            let (status, headers) = (answer.status, answer.headers.clone());
            assert_eq!(waits(&Ok(answer)), expected, "{status} {headers:?}");
        }
    }

    #[tokio::test]
    async fn a_request_that_cannot_connect_is_repeated_three_times() {
        // Bound and dropped, so nothing listens on the port.
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .and_then(|listener| listener.local_addr())
            .expect("a free port")
            .port();
        let github = GitHub::at(&format!("http://127.0.0.1:{port}"), "t").expect("a client");
        let outcome = github.attempt(Request::Get("/")).await;
        assert!(outcome.is_err());
        assert_eq!(waits(&outcome), [1, 4, 9]);
    }

    #[tokio::test]
    async fn a_url_that_is_not_valid_is_not_repeated() {
        let github = GitHub::new("t").expect("a client");
        let outcome = github.attempt(Request::Get("/repos/a b")).await;
        assert!(outcome.is_err());
        assert_eq!(waits(&outcome), [0; 0]);
    }

    #[test]
    fn the_next_page_is_found_among_the_links() {
        let next = |link| next_page(&answer(200, &[("link", link)], "").headers);
        assert_eq!(
            next(r#"<https://x/?page=1>; rel="prev", <https://x/?page=3>; rel="next""#).as_deref(),
            Some("https://x/?page=3")
        );
        assert_eq!(next(r#"<https://x/?page=1>; rel="first""#), None);
        assert_eq!(next_page(&HeaderMap::new()), None);
    }
}
