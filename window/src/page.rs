//! One pull request: who it waits on now, then the timeline that led there.
//!
//! Sizes and spacing are those of `web/src/routes/pull-request.tsx` and
//! `web/src/components/timeline.tsx`, whose Tailwind steps are 4px each.

mod timeline;
mod verdict;

use std::collections::{BTreeMap, HashMap, HashSet};

use anyhow::Context as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, SharedString, Window, div, img, px, relative,
};
use steward::github::{Conversation, GitHub};
use steward::views::PullRequest;
use tokio::runtime::Handle;

use self::timeline::previews;
use self::verdict::{verdict, waits};
use crate::events::{Entry, entries, since};
use crate::look::{Look, MONO, SANS};
use crate::parts::{button, icon, label, opens, row};

/// The pull request on screen.
#[derive(Clone)]
pub struct Subject {
    pub owner: String,
    pub name: String,
    pub number: u64,
}

impl Subject {
    /// Reads `owner/name#number`.
    pub fn parse(text: &str) -> anyhow::Result<Self> {
        let parts = text
            .split_once('#')
            .and_then(|(repository, number)| Some((repository.split_once('/')?, number)));
        let ((owner, name), number) =
            parts.with_context(|| format!("read {text:?} as owner/name#number"))?;
        Ok(Self {
            owner: owner.to_owned(),
            name: name.to_owned(),
            number: number.parse().context("read the number")?,
        })
    }

    fn url(&self, rest: &str) -> String {
        format!("https://github.com/{}/{}/{rest}", self.owner, self.name)
    }
}

pub struct Page {
    subject: Subject,
    pull: PullRequest,
    entries: Vec<Entry>,
    /// `None` until GitHub answers.
    conversation: Option<Result<Conversation, String>>,
    /// The first words of each text, shown while its line is closed.
    previews: HashMap<String, SharedString>,
    /// The URL of each account's picture.
    avatars: HashMap<String, SharedString>,
    colours: BTreeMap<String, String>,
    /// The entries opened, or closed if they start open, by index.
    toggled: HashSet<usize>,
    collapsed: bool,
    whole_description: bool,
}

impl Page {
    pub fn new(
        subject: Subject,
        pull: PullRequest,
        github: GitHub,
        runtime: &Handle,
        cx: &mut Context<Self>,
    ) -> Self {
        let Subject {
            owner,
            name,
            number,
        } = subject.clone();
        let asked = github.clone();
        let conversation =
            runtime.spawn(async move { asked.conversation(&owner, &name, number).await });
        cx.spawn(async move |page, cx| {
            let answer = match conversation.await {
                Ok(answer) => answer.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            page.update(cx, |page, cx| {
                if let Ok(conversation) = &answer {
                    page.previews = previews(conversation);
                }
                page.conversation = Some(answer);
                cx.notify();
            })
        })
        .detach();

        let logins: HashSet<String> = pull
            .events
            .iter()
            .filter_map(|event| event.actor.clone())
            .chain(pull.standing.author.clone())
            .collect();
        for login in logins {
            let asked = github.clone();
            let of = login.clone();
            let avatar = runtime.spawn(async move { asked.avatar(&of).await });
            cx.spawn(async move |page, cx| {
                // Without a picture the initial stays, as it does for a deleted account.
                if let Ok(Ok(Some(url))) = avatar.await {
                    page.update(cx, |page, cx| {
                        page.avatars.insert(login, url.into());
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }

        let Subject { owner, name, .. } = subject.clone();
        let colours = runtime.spawn(async move { github.label_colours(&owner, &name).await });
        cx.spawn(async move |page, cx| {
            // Without colours the labels are drawn in grey.
            if let Ok(Ok(colours)) = colours.await {
                page.update(cx, |page, cx| {
                    page.colours = colours;
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();

        Self {
            entries: entries(&pull.events, &pull.episodes),
            subject,
            pull,
            conversation: None,
            previews: HashMap::new(),
            avatars: HashMap::new(),
            colours: BTreeMap::new(),
            toggled: HashSet::new(),
            collapsed: false,
            whole_description: false,
        }
    }

    fn avatar(&self, login: Option<&str>, size: f32, look: &Look) -> AnyElement {
        let look = *look;
        let initial: SharedString = login
            .and_then(|login| login.chars().next())
            .unwrap_or('?')
            .to_uppercase()
            .to_string()
            .into();
        let without = move || {
            row()
                .flex_none()
                .justify_center()
                .size(px(size))
                .rounded_full()
                .bg(look.muted)
                .text_size(px(9.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(look.muted_foreground)
                .child(initial.clone())
                .into_any_element()
        };
        match login.and_then(|login| self.avatars.get(login)) {
            Some(url) => img(url.clone())
                .flex_none()
                .size(px(size))
                .rounded_full()
                .with_fallback(without.clone())
                .with_loading(without)
                .into_any_element(),
            None => without(),
        }
    }

    fn header(&self, look: &Look) -> impl IntoElement {
        let standing = &self.pull.standing;
        let opened = self.pull.events.iter().find(|event| event.kind == "opened");
        let title = standing
            .title
            .clone()
            .unwrap_or_else(|| format!("Pull request #{}", standing.number));
        let author = standing
            .author
            .clone()
            .unwrap_or_else(|| "author since deleted".to_owned());
        div()
            .pb(px(24.))
            .child(
                div()
                    .text_size(px(22.))
                    .line_height(relative(1.25))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                row()
                    .gap(px(8.))
                    .pt(px(10.))
                    .text_size(px(13.))
                    .text_color(look.muted_foreground)
                    .child(self.avatar(standing.author.as_deref(), 18., look))
                    .child(div().text_color(look.foreground).child(author))
                    .child(
                        div()
                            .font_family(MONO)
                            .child(format!("#{}", standing.number)),
                    )
                    .children(
                        opened
                            .map(|event| format!("opened {} ago", since(event.occurred_at, None))),
                    ),
            )
    }

    /// The column beside the timeline.
    fn facts(&self, look: &Look) -> impl IntoElement {
        let labels = &self.pull.standing.labels;
        let waits = waits(&self.pull.episodes)
            .into_iter()
            .map(|(holder, spent)| {
                row().justify_between().child(holder).child(
                    div()
                        .font_family(MONO)
                        .text_size(px(12.))
                        .text_color(look.muted_foreground)
                        .child(spent),
                )
            });
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(208.))
            .gap(px(24.))
            .text_size(px(13.))
            .child(
                fact("TIME SPENT WAITING ON", look)
                    .child(div().flex().flex_col().gap(px(6.)).children(waits)),
            )
            .when(!labels.is_empty(), |facts| {
                let chips = labels
                    .iter()
                    .map(|name| label(name, self.colours.get(name), look));
                facts.child(
                    fact("LABELS", look)
                        .child(div().flex().flex_wrap().gap(px(6.)).children(chips)),
                )
            })
    }
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *cx.global::<Look>();
        let standing = &self.pull.standing;
        let github = self.subject.url(&format!("pull/{}", standing.number));
        div()
            .id("page")
            .size_full()
            .overflow_y_scroll()
            .bg(look.background)
            .text_color(look.foreground)
            .font_family(SANS)
            .text_size(px(16.))
            .line_height(relative(1.5))
            .px(px(32.))
            .py(px(24.))
            .child(
                div()
                    .mx_auto()
                    .max_w(px(1088.))
                    .child(
                        row()
                            .justify_between()
                            .pb(px(16.))
                            .child(
                                button("inbox", &look)
                                    .ml(px(-8.))
                                    .text_color(look.muted_foreground)
                                    .child(icon("arrow-left", 12., look.muted_foreground))
                                    .child("Inbox"),
                            )
                            .child(
                                button("github", &look)
                                    .border_color(look.button_border)
                                    .bg(look.button)
                                    .on_click(opens(github))
                                    .child("Open on GitHub")
                                    .child(icon("external-link", 12., look.foreground)),
                            ),
                    )
                    .child(self.header(&look))
                    .child(verdict(standing, &look))
                    .when(!standing.state.is_finished(), |page| {
                        page.child(
                            row().px(px(20.)).pt(px(12.)).child(
                                button("hold", &look)
                                    .border_color(look.button_border)
                                    .bg(look.button)
                                    .child("Hold"),
                            ),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(48.))
                            .pt(px(32.))
                            .child(self.timeline(&look, cx))
                            .child(self.facts(&look)),
                    ),
            )
    }
}

fn fact(title: &'static str, look: &Look) -> Div {
    div().child(
        div()
            .pb(px(8.))
            .text_size(px(11.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(look.muted_foreground)
            .child(title),
    )
}
