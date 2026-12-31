//! Reads a repository from GitHub's API.

mod conversation;
mod graphql;
pub mod normalize;

use std::collections::{BTreeMap, BTreeSet};
use std::time::Duration;

use futures_util::{Stream, TryStreamExt, stream};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use jiff::Timestamp;
use octocrab::Octocrab;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use steward_core::model::Event;
use url::Url;

pub use conversation::{Conversation, Note, Reference, Text};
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
    repeats: bool,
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
        Ok(Self {
            client,
            repeats: true,
        })
    }

    /// A connection that does not repeat a failed request, for a screen that is waiting
    /// for the answer. It shares this one's client.
    ///
    /// A sync waits up to 14 seconds for a lost connection to come back, and up to an
    /// hour for a rate limit. A screen should say what is wrong instead.
    #[must_use]
    pub fn for_a_screen(&self) -> Self {
        Self {
            client: self.client.clone(),
            repeats: false,
        }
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

    /// The colour of every label the repository defines, as six hex digits, by name.
    ///
    /// # Errors
    ///
    /// If GitHub does not answer, or refuses the request.
    pub async fn label_colours(
        &self,
        owner: &str,
        name: &str,
    ) -> Result<BTreeMap<String, String>, Error> {
        self.pages(format!("/repos/{owner}/{name}/labels?per_page={PAGE}"))
            .map_ok(|label: Label| (label.name, label.color))
            .try_collect()
            .await
    }

    /// The URL of an account's picture, or `None` if there is no such account.
    ///
    /// Asked of the API because `github.com/<login>.png` has no picture for a GitHub
    /// App, whose login ends in `[bot]`.
    ///
    /// # Errors
    ///
    /// If GitHub does not answer, or refuses the request for another reason.
    pub async fn avatar(&self, login: &str) -> Result<Option<String>, Error> {
        let login = login.replace('[', "%5B").replace(']', "%5D");
        let url = format!("/users/{login}");
        match self.send(Request::Get(&url)).await {
            Ok(answer) => {
                let account: Account = read(&url, &answer.body)?;
                Ok(Some(sized(account.avatar_url)))
            }
            Err(Error::Refused {
                status: StatusCode::NOT_FOUND,
                ..
            }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Every item of a REST list, which GitHub sends in pages.
    fn pages<T: DeserializeOwned>(&self, first: String) -> impl Stream<Item = Result<T, Error>> {
        self.pages_with(|url| Request::Get(url), first)
    }

    /// Every item of a REST list, with each page asked for by `request`.
    fn pages_with<T: DeserializeOwned>(
        &self,
        request: fn(&str) -> Request<'_>,
        first: String,
    ) -> impl Stream<Item = Result<T, Error>> {
        stream::try_unfold(Some(first), move |url| async move {
            let Some(url) = url else { return Ok(None) };
            let answer = self.send(request(&url)).await?;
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
            if self.repeats
                && let Some(pause) = wait(&outcome, retries, Timestamp::now())
            {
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
            Request::GetHtml(url) => {
                let accept = HeaderValue::from_static("application/vnd.github.full+json");
                let headers = HeaderMap::from_iter([(header::ACCEPT, accept)]);
                self.client._get_with_headers(url, Some(headers)).await?
            }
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
    /// Asks for `body_html` too: the Markdown as GitHub renders it, with mentions and
    /// issue numbers linked. Uploaded images get signed URLs that expire within minutes.
    GetHtml(&'a str),
    Query(&'a Value),
}

impl<'a> Request<'a> {
    fn url(self) -> &'a str {
        match self {
            Self::Get(url) | Self::GetHtml(url) => url,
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
struct Label {
    name: String,
    color: String,
}

#[derive(Deserialize)]
struct Account {
    avatar_url: Url,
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

/// How wide a picture to ask for, in pixels.
///
/// The interface draws none above 22 CSS pixels, so 64 is sharp on a display with two
/// pixels to each, and soft on one with three. Without a size GitHub sends the whole
/// upload.
const AVATAR_PIXELS: &str = "64";

/// Sets the `s` parameter of an avatar's URL and keeps the others.
fn sized(mut url: Url) -> String {
    let others: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "s")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();
    url.query_pairs_mut()
        .clear()
        .extend_pairs(others)
        .append_pair("s", AVATAR_PIXELS);
    url.into()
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
    fn an_avatar_url_carries_the_size_asked_for() {
        let sized = |url: &str| sized(url.parse().expect("a URL"));
        let avatar = "https://avatars.githubusercontent.com/u/5430905";
        assert_eq!(
            sized(&format!("{avatar}?v=4")),
            format!("{avatar}?v=4&s=64")
        );
        assert_eq!(sized(avatar), format!("{avatar}?s=64"));
        // A size already there is replaced rather than repeated.
        assert_eq!(
            sized(&format!("{avatar}?s=200&v=4")),
            format!("{avatar}?v=4&s=64")
        );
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
