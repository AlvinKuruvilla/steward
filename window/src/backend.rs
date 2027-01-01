//! Answers the screens' questions from the database, the rules in steward.toml, and GitHub.
//!
//! Every question is answered on Tokio, where a slow answer cannot freeze the window.

use std::collections::BTreeMap;
use std::fmt::Display;
use std::future::Future;
use std::path::{Path, PathBuf};

use gpui_kit::{App, Global};
use steward::github::{self, Conversation, GitHub};
use steward::rules;
use steward::sync::Syncs;
use steward::views::{self, Held, PullRequest, Repository, Standing, Until, Which};
use steward_store::Store;
use tokio::runtime::Handle;

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RepositoryName {
    pub owner: String,
    pub name: String,
}

impl RepositoryName {
    /// Reads `owner/name`.
    pub fn parse(text: &str) -> Option<Self> {
        let (owner, name) = text.split_once('/')?;
        let valid = |part: &str| !part.is_empty() && !part.contains(['/', ' ']);
        (valid(owner) && valid(name)).then(|| Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
        })
    }

    /// The address of a page of this repository on GitHub.
    pub fn url(&self, rest: &str) -> String {
        format!("https://github.com/{self}/{rest}")
    }
}

impl Display for RepositoryName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}/{}", self.owner, self.name)
    }
}

impl From<&Repository> for RepositoryName {
    fn from(repository: &Repository) -> Self {
        Self {
            owner: repository.owner.clone(),
            name: repository.name.clone(),
        }
    }
}

/// A clone shares the connection to GitHub and the running syncs.
#[derive(Clone)]
pub struct Backend {
    /// Holds `steward.db` and `steward.toml`.
    data: PathBuf,
    /// The connection to GitHub, or why there is none.
    github: Result<GitHub, String>,
    syncs: Syncs,
    runtime: Handle,
}

impl Global for Backend {}

/// An error as a screen shows it.
fn shown(error: impl Display) -> String {
    error.to_string()
}

impl Backend {
    /// Connects with the token in `GITHUB_TOKEN`.
    ///
    /// TODO(alvin): an installed app is not started from a shell, so it needs another way to
    /// get a token.
    pub fn new(data: PathBuf, runtime: Handle) -> Self {
        let github = match std::env::var("GITHUB_TOKEN") {
            Ok(token) if !token.is_empty() => {
                let _inside = runtime.enter();
                GitHub::new(token).map_err(shown)
            }
            _ => Err("GITHUB_TOKEN is not set".to_owned()),
        };
        Self {
            data,
            github,
            syncs: Syncs::default(),
            runtime,
        }
    }

    pub fn of(cx: &App) -> Self {
        cx.global::<Self>().clone()
    }

    pub fn data(&self) -> &Path {
        &self.data
    }

    fn database(&self) -> PathBuf {
        self.data.join("steward.db")
    }

    /// Opens the database for one question, so that no two threads share a connection.
    fn read<T, Q>(&self, question: Q) -> impl Future<Output = Result<T, String>> + use<T, Q>
    where
        T: Send + 'static,
        Q: FnOnce(&Store) -> Result<T, String> + Send + 'static,
    {
        let database = self.database();
        let answer = self
            .runtime
            .spawn_blocking(move || question(&Store::open(&database).map_err(shown)?));
        async move { answer.await.map_err(shown)? }
    }

    fn ask<T, F, Q>(&self, question: Q) -> impl Future<Output = Result<T, String>> + use<T, F, Q>
    where
        T: Send + 'static,
        Q: FnOnce(GitHub) -> F,
        F: Future<Output = Result<T, github::Error>> + Send + 'static,
    {
        let answer = self
            .github
            .as_ref()
            .map(|github| self.runtime.spawn(question(github.for_a_screen())))
            .map_err(Clone::clone);
        async move { answer?.await.map_err(shown)?.map_err(shown) }
    }

    pub fn repositories(&self) -> impl Future<Output = Result<Vec<Repository>, String>> + use<> {
        let syncs = self.syncs.clone();
        self.read(move |store| views::repositories(store, syncs.all()).map_err(shown))
    }

    /// Starts reading a repository's history in the background.
    pub fn start_sync(&self, repository: &RepositoryName) -> Result<(), String> {
        let github = self.github.clone()?;
        let _inside = self.runtime.enter();
        let RepositoryName { owner, name } = repository;
        self.syncs.start(github, self.database(), owner, name);
        Ok(())
    }

    /// The open pull requests.
    pub fn queue(
        &self,
        repository: &RepositoryName,
    ) -> impl Future<Output = Result<Vec<Standing>, String>> + use<> {
        let (data, RepositoryName { owner, name }) = (self.data.clone(), repository.clone());
        self.read(move |store| {
            // Read for each question, so that an edit to the file applies at once.
            let rules = rules::load(&data, &owner, &name).map_err(shown)?;
            views::queue(store, &rules, &owner, &name, Which::Open).map_err(shown)
        })
    }

    pub fn pull_request(
        &self,
        repository: &RepositoryName,
        number: u64,
    ) -> impl Future<Output = Result<PullRequest, String>> + use<> {
        let (data, RepositoryName { owner, name }) = (self.data.clone(), repository.clone());
        self.read(move |store| {
            let rules = rules::load(&data, &owner, &name).map_err(shown)?;
            views::pull_request(store, &rules, &owner, &name, number).map_err(shown)
        })
    }

    pub fn place_hold(
        &self,
        repository: &RepositoryName,
        number: u64,
        until: Until,
    ) -> impl Future<Output = Result<Held, String>> + use<> {
        let RepositoryName { owner, name } = repository.clone();
        self.read(move |store| {
            views::place_hold(store, &owner, &name, number, &until).map_err(shown)
        })
    }

    pub fn clear_hold(
        &self,
        repository: &RepositoryName,
        number: u64,
    ) -> impl Future<Output = Result<(), String>> + use<> {
        let RepositoryName { owner, name } = repository.clone();
        self.read(move |store| views::clear_hold(store, &owner, &name, number).map_err(shown))
    }

    pub fn conversation(
        &self,
        repository: &RepositoryName,
        number: u64,
    ) -> impl Future<Output = Result<Conversation, String>> + use<> {
        let RepositoryName { owner, name } = repository.clone();
        self.ask(move |github| async move { github.conversation(&owner, &name, number).await })
    }

    /// The URL of an account's picture, or `None` if there is no such account.
    pub fn avatar(
        &self,
        login: String,
    ) -> impl Future<Output = Result<Option<String>, String>> + use<> {
        self.ask(move |github| async move { github.avatar(&login).await })
    }

    /// Every label's colour as six hex digits, by the label's name.
    pub fn label_colours(
        &self,
        repository: &RepositoryName,
    ) -> impl Future<Output = Result<BTreeMap<String, String>, String>> + use<> {
        let RepositoryName { owner, name } = repository.clone();
        self.ask(move |github| async move { github.label_colours(&owner, &name).await })
    }
}

#[cfg(test)]
mod tests {
    use super::RepositoryName;

    #[test]
    fn a_repository_is_an_owner_and_a_name() {
        let parsed = RepositoryName::parse("precogly/precogly").expect("it has both parts");
        assert_eq!(parsed.to_string(), "precogly/precogly");
        for text in ["", "precogly", "/precogly", "precogly/", "a/b/c", "a/b c"] {
            assert_eq!(RepositoryName::parse(text), None, "{text:?}");
        }
    }
}
