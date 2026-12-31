//! What GitHub has said about accounts and labels, kept until the app closes.
//!
//! Every screen draws from the same answers, so an account is looked up again only after a
//! failed lookup.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::prelude::*;
use gpui_kit::{App, Context, Entity, Global, SharedString};

use crate::backend::{Backend, RepositoryName};

#[derive(Default)]
pub struct Answers {
    /// The URL of each account's picture, by login. `None` while GitHub has not answered,
    /// and for an account that no longer exists.
    avatars: HashMap<String, Option<SharedString>>,
    colours: HashMap<RepositoryName, BTreeMap<String, String>>,
}

struct Shared(Entity<Answers>);

impl Global for Shared {}

impl Answers {
    pub fn install(cx: &mut App) {
        let answers = cx.new(|_| Self::default());
        cx.set_global(Shared(answers));
    }

    pub fn of(cx: &App) -> Entity<Self> {
        cx.global::<Shared>().0.clone()
    }

    pub fn avatar(&self, login: &str) -> Option<&SharedString> {
        self.avatars.get(login)?.as_ref()
    }

    pub fn colour(&self, repository: &RepositoryName, label: &str) -> Option<&String> {
        self.colours.get(repository)?.get(label)
    }

    /// Looks up the accounts that are neither answered nor being looked up.
    pub fn ask_avatars(
        &mut self,
        logins: impl IntoIterator<Item = String>,
        cx: &mut Context<Self>,
    ) {
        for login in logins {
            if self.avatars.contains_key(&login) {
                continue;
            }
            self.avatars.insert(login.clone(), None);
            let answer = Backend::of(cx).avatar(login.clone());
            cx.spawn(async move |answers, cx| {
                let answer = answer.await;
                answers.update(cx, |answers, cx| {
                    match answer {
                        Ok(url) => answers.avatars.insert(login, url.map(Into::into)),
                        // Forgotten, so that the next screen to need it asks again.
                        Err(_) => answers.avatars.remove(&login),
                    };
                    cx.notify();
                })
            })
            .detach();
        }
    }

    /// Looks up a repository's label colours, unless they are already answered or being
    /// looked up.
    pub fn ask_colours(&mut self, repository: &RepositoryName, cx: &mut Context<Self>) {
        if self.colours.contains_key(repository) {
            return;
        }
        self.colours.insert(repository.clone(), BTreeMap::new());
        let answer = Backend::of(cx).label_colours(repository);
        let repository = repository.clone();
        cx.spawn(async move |answers, cx| {
            let answer = answer.await;
            answers.update(cx, |answers, cx| {
                match answer {
                    Ok(colours) => answers.colours.insert(repository, colours),
                    Err(_) => answers.colours.remove(&repository),
                };
                cx.notify();
            })
        })
        .detach();
    }
}
