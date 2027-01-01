//! One pull request: who it waits on now, then the timeline that led there.
//!
//! Sizes and spacing are those of `web/src/routes/pull-request.tsx` and
//! `web/src/components/timeline.tsx`, whose Tailwind steps are 4px each.

mod hold;
mod timeline;
mod verdict;

use std::collections::{HashMap, HashSet};

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Div, Entity, EventEmitter, FontWeight, SharedString, Window, div, px, relative,
};
use steward::github::Conversation;
use steward::views::PullRequest;

use self::hold::Hold;
use self::timeline::previews;
use self::verdict::{verdict, waits};
use crate::answers::Answers;
use crate::backend::{Backend, RepositoryName};
use crate::events::{Entry, entries, since};
use crate::look::{Look, MONO, SANS};
use crate::parts::{avatar, button, icon, label, opens, row};

/// The pull request on screen.
#[derive(Clone)]
pub struct Subject {
    pub repository: RepositoryName,
    pub number: u64,
}

impl Subject {
    /// Reads `owner/name#number`.
    pub fn parse(text: &str) -> Option<Self> {
        let (repository, number) = text.split_once('#')?;
        Some(Self {
            repository: RepositoryName::parse(repository)?,
            number: number.parse().ok()?,
        })
    }
}

/// The reader asked to go back to the inbox.
pub struct Left;

impl EventEmitter<Left> for Page {}

pub struct Page {
    subject: Subject,
    pull: PullRequest,
    /// `None` if the pull request is finished.
    hold: Option<Entity<Hold>>,
    entries: Vec<Entry>,
    /// `None` until GitHub answers.
    conversation: Option<Result<Conversation, String>>,
    /// The first words of each text, shown while its line is closed.
    previews: HashMap<String, SharedString>,
    /// The entries opened, or closed if they start open, by index.
    toggled: HashSet<usize>,
    collapsed: bool,
    whole_description: bool,
}

impl Page {
    pub fn new(subject: Subject, pull: PullRequest, cx: &mut Context<Self>) -> Self {
        let conversation = Backend::of(cx).conversation(&subject.repository, subject.number);
        cx.spawn(async move |page, cx| {
            let answer = conversation.await;
            page.update(cx, |page, cx| {
                if let Ok(conversation) = &answer {
                    page.previews = previews(conversation);
                }
                page.conversation = Some(answer);
                cx.notify();
            })
        })
        .detach();

        let answers = Answers::of(cx);
        cx.observe(&answers, |_, _, cx| cx.notify()).detach();
        answers.update(cx, |answers, cx| {
            let actors = pull.events.iter().filter_map(|event| event.actor.clone());
            answers.ask_avatars(actors.chain(pull.standing.author.clone()), cx);
            answers.ask_colours(&subject.repository, cx);
        });

        let hold = (!pull.standing.state.is_finished()).then(|| {
            let mut people = Vec::new();
            for event in pull.events.iter().filter(|event| !event.actor_is_bot) {
                if let Some(actor) = event
                    .actor
                    .as_ref()
                    .filter(|actor| !people.contains(*actor))
                {
                    people.push(actor.clone());
                }
            }
            let held = pull.standing.hold.clone();
            cx.new(|_| Hold::new(subject.clone(), held, people))
        });

        Self {
            hold,
            entries: entries(&pull.events, &pull.episodes),
            subject,
            pull,
            conversation: None,
            previews: HashMap::new(),
            toggled: HashSet::new(),
            collapsed: false,
            whole_description: false,
        }
    }

    fn header(&self, look: &Look, cx: &App) -> impl IntoElement {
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
                    .child(avatar(standing.author.as_deref(), 18., look, cx))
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
    fn facts(&self, look: &Look, cx: &App) -> impl IntoElement {
        let labels = &self.pull.standing.labels;
        let answers = Answers::of(cx);
        let answers = answers.read(cx);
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
                    .map(|name| label(name, answers.colour(&self.subject.repository, name), look));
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
        let github = self
            .subject
            .repository
            .url(&format!("pull/{}", standing.number));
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
                                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Left)))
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
                    .child(self.header(&look, cx))
                    .child(verdict(standing, &look))
                    .children(
                        self.hold
                            .clone()
                            .map(|hold| div().px(px(20.)).pt(px(12.)).child(hold)),
                    )
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .gap(px(48.))
                            .pt(px(32.))
                            .child(self.timeline(&look, cx))
                            .child(self.facts(&look, cx)),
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
