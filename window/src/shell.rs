//! The frame around every screen: the repositories on the left, a header, and the screen.

mod header;
mod shortcuts;
mod sidebar;

use std::time::Duration;

use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, Entity, FocusHandle, Focusable, FontWeight, KeyBinding,
    NoAction, Task, Window, actions, div, px, relative,
};
use steward::views::Repository;

use self::shortcuts::Shortcuts;
use crate::backend::{Backend, RepositoryName};
use crate::inbox::{Chosen, Inbox};
use crate::look::{Look, MONO, SANS};
use crate::page::{Left, Page, Subject};

actions!(shell, [ShowShortcuts]);

const SCREEN: &str = "Screen";

/// The context the kit gives every text box.
const TEXT_BOX: &str = "Input";

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("?", ShowShortcuts, Some(SCREEN)),
        // A text box on the screen is inside the screen's context too. Without this, a `?`
        // typed there would show the shortcuts.
        KeyBinding::new("?", NoAction {}, Some(TEXT_BOX)),
    ]);
    shortcuts::init(cx);
}

pub struct Shell {
    /// `None` until the database has listed them.
    repositories: Option<Vec<Repository>>,
    /// Why the repositories or a pull request could not be read.
    problem: Option<String>,
    inbox: Option<Entity<Inbox>>,
    /// Shown in place of the inbox. The inbox is kept, so going back finds the same groups
    /// open and the cursor on the same row.
    page: Option<Entity<Page>>,
    opening: Task<()>,
    watching: Task<()>,
    to_read: Entity<InputState>,
    /// Why the repository in the text box could not be read.
    not_started: Option<String>,
    shortcuts: Entity<Shortcuts>,
    /// Focused while a pull request is shown or there is no inbox.
    screen: FocusHandle,
}

impl Shell {
    pub fn new(first: Option<Subject>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let to_read = cx.new(|cx| InputState::new(window, cx).placeholder("owner/repo"));
        cx.subscribe_in(&to_read, window, |shell, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                shell.read_typed(window, cx);
            }
            cx.notify();
        })
        .detach();
        let mut shell = Self {
            repositories: None,
            problem: None,
            inbox: None,
            page: None,
            opening: Task::ready(()),
            watching: Task::ready(()),
            to_read,
            not_started: None,
            shortcuts: cx.new(Shortcuts::new),
            screen: cx.focus_handle(),
        };
        if let Some(subject) = first {
            shell.select(subject.repository.clone(), window, cx);
            shell.open(subject, window, cx);
        }
        shell.watch(window, cx);
        shell
    }

    /// Lists the repositories now, then every second for as long as one is syncing.
    fn watch(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let backend = Backend::of(cx);
        self.watching = cx.spawn_in(window, async move |shell, cx| {
            loop {
                let listing = backend.repositories().await;
                let syncing = shell.update_in(cx, |shell, window, cx| {
                    shell.list(listing, window, cx);
                    let mut listed = shell.repositories.iter().flatten();
                    listed.any(|repository| repository.syncing)
                });
                if !syncing.unwrap_or(false) {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        });
    }

    fn list(
        &mut self,
        listing: Result<Vec<Repository>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let was_syncing = self.selected(cx).is_some_and(|known| known.syncing);
        match listing {
            Ok(repositories) => self.repositories = Some(repositories),
            Err(error) => self.problem = Some(error),
        }
        let first = self.repositories.iter().flatten().next();
        if let (None, Some(first)) = (&self.inbox, first) {
            self.select(first.into(), window, cx);
        }
        let is_syncing = self.selected(cx).is_some_and(|known| known.syncing);
        if let (true, false, Some(inbox)) = (was_syncing, is_syncing, &self.inbox) {
            inbox.update(cx, Inbox::reload);
        }
        cx.notify();
    }

    /// The repository on screen, as it was last listed.
    fn selected(&self, cx: &App) -> Option<&Repository> {
        let name = self.inbox.as_ref()?.read(cx).repository();
        self.repositories
            .iter()
            .flatten()
            .find(|known| RepositoryName::from(*known) == *name)
    }

    fn select(&mut self, repository: RepositoryName, window: &mut Window, cx: &mut Context<Self>) {
        let same = self
            .inbox
            .as_ref()
            .is_some_and(|inbox| *inbox.read(cx).repository() == repository);
        if !same {
            let inbox = cx.new(|cx| Inbox::new(repository, cx));
            cx.subscribe_in(
                &inbox,
                window,
                |shell, inbox, chosen: &Chosen, window, cx| {
                    let subject = Subject {
                        repository: inbox.read(cx).repository().clone(),
                        number: chosen.0,
                    };
                    shell.open(subject, window, cx);
                },
            )
            .detach();
            self.inbox = Some(inbox);
        }
        self.show_inbox(window, cx);
    }

    fn show_inbox(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.opening = Task::ready(());
        self.problem = None;
        if self.page.take().is_some()
            && let Some(inbox) = &self.inbox
        {
            inbox.update(cx, Inbox::reload);
        }
        self.focus_screen(window, cx);
        cx.notify();
    }

    /// Shows a pull request once it is read. The screen before it stays until then.
    fn open(&mut self, subject: Subject, window: &mut Window, cx: &mut Context<Self>) {
        let pull = Backend::of(cx).pull_request(&subject.repository, subject.number);
        self.opening = cx.spawn_in(window, async move |shell, cx| {
            let pull = pull.await;
            shell
                .update_in(cx, |shell, window, cx| {
                    match pull {
                        Ok(pull) => {
                            let page = cx.new(|cx| Page::new(subject, pull, cx));
                            cx.subscribe_in(&page, window, |shell, _, _: &Left, window, cx| {
                                shell.show_inbox(window, cx);
                            })
                            .detach();
                            shell.problem = None;
                            shell.page = Some(page);
                            shell.focus_screen(window, cx);
                        }
                        Err(error) => shell.problem = Some(error),
                    }
                    cx.notify();
                })
                .ok();
        });
    }

    fn focus_screen(&self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = match (&self.page, &self.inbox) {
            (None, Some(inbox)) => inbox.focus_handle(cx),
            _ => self.screen.clone(),
        };
        window.focus(&focus, cx);
    }

    /// Starts reading the repository named in the header's text box.
    fn read_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.to_read.read(cx).value();
        if typed.trim().is_empty() {
            return;
        }
        let started = RepositoryName::parse(typed.trim())
            .ok_or_else(|| "expected owner/repo".to_owned())
            .and_then(|repository| Backend::of(cx).start_sync(&repository));
        if started.is_ok() {
            self.to_read
                .update(cx, |input, cx| input.set_value("", window, cx));
            self.watch(window, cx);
        }
        self.not_started = started.err();
        cx.notify();
    }

    fn screen(&self, look: &Look, cx: &App) -> AnyElement {
        if let Some(page) = &self.page {
            return page.clone().into_any_element();
        }
        match (&self.inbox, self.selected(cx)) {
            (_, Some(selected)) if selected.syncing => {
                notice(format!("Reading {}", RepositoryName::from(selected)), look)
                    .child(
                        div()
                            .flex()
                            .gap(px(4.))
                            .child(
                                div()
                                    .font_family(MONO)
                                    .text_color(look.foreground)
                                    .child(selected.pull_requests_read.to_string()),
                            )
                            .child("pull requests so far."),
                    )
                    .child(
                        "Every timeline event is stored as it arrives, so this happens once per \
                         repository.",
                    )
                    .into_any_element()
            }
            (Some(inbox), _) => inbox.clone().into_any_element(),
            (None, _) if self.repositories.is_none() => div().into_any_element(),
            (None, _) => notice("Nothing read yet".to_owned(), look)
                .child(
                    "Steward reads a repository's pull request history into an append-only log, \
                     then works out what is waiting on whom. It never writes to GitHub.",
                )
                .child(
                    "Put an owner/repo in the box above. A few hundred pull requests take about \
                     half a minute.",
                )
                .into_any_element(),
        }
    }
}

/// A centred title on an empty screen. Callers add the explanation as children.
fn notice(title: String, look: &Look) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .mx_auto()
        .max_w(px(384.))
        .pt(px(112.))
        .gap(px(8.))
        .text_center()
        .text_size(px(14.))
        .line_height(relative(1.625))
        .text_color(look.muted_foreground)
        .child(
            div()
                .font_weight(FontWeight::MEDIUM)
                .text_color(look.foreground)
                .child(title),
        )
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *cx.global::<Look>();
        div()
            .flex()
            .size_full()
            .bg(look.background)
            .text_color(look.foreground)
            .font_family(SANS)
            .text_size(px(16.))
            .line_height(relative(1.5))
            .on_action(cx.listener(|shell, _: &ShowShortcuts, window, cx| {
                shell
                    .shortcuts
                    .update(cx, |shortcuts, cx| shortcuts.open(window, cx));
            }))
            .child(self.sidebar(&look, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(self.header(&look, window, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .key_context(SCREEN)
                            .track_focus(&self.screen)
                            .child(self.screen(&look, cx)),
                    ),
            )
            .child(self.shortcuts.clone())
    }
}
