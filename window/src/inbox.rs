//! A repository's open pull requests, in groups, with the longest wait first in each.

mod group;

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Div, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding,
    Pixels, ScrollHandle, Stateful, Task, Window, actions, canvas, div, point, px, relative,
};
use jiff::Timestamp;
use jiff::tz::TimeZone;
use steward::views::Standing;

use self::group::{Group, grouped};
use crate::answers::Answers;
use crate::backend::{Backend, RepositoryName};
use crate::events::since;
use crate::holds::{lifted_by, on_hold, waiting_for};
use crate::look::{Look, MONO};
use crate::parts::{avatar, follow, icon, label, row, state_mark, tooltip};

actions!(inbox, [Next, Previous, Open, OpenOnGitHub]);

const CONTEXT: &str = "Inbox";

/// The space kept between the cursor's row and the edge of the screen: the page's own
/// vertical padding.
const REVEAL_MARGIN: Pixels = px(24.);

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("j", Next, Some(CONTEXT)),
        KeyBinding::new("down", Next, Some(CONTEXT)),
        KeyBinding::new("k", Previous, Some(CONTEXT)),
        KeyBinding::new("up", Previous, Some(CONTEXT)),
        KeyBinding::new("enter", Open, Some(CONTEXT)),
        KeyBinding::new("o", OpenOnGitHub, Some(CONTEXT)),
    ]);
}

/// The reader chose the pull request with this number.
pub struct Chosen(pub u64);

impl EventEmitter<Chosen> for Inbox {}

pub struct Inbox {
    repository: RepositoryName,
    /// `None` until the first read of the queue ends.
    queue: Option<Result<Vec<Standing>, String>>,
    groups: Vec<(Group, Vec<usize>)>,
    /// The groups opened, or closed if they start open.
    toggled: HashSet<Group>,
    /// The row the keyboard is on, counted over the rows of the open groups.
    cursor: usize,
    /// Why each hold that could not be dismissed is still there, by pull request.
    not_dismissed: HashMap<u64, String>,
    loading: Task<()>,
    focus: FocusHandle,
    scroll: ScrollHandle,
    /// Set when the keyboard moves the cursor, until its row has been scrolled into view.
    reveal: Rc<Cell<bool>>,
}

impl Inbox {
    pub fn new(repository: RepositoryName, cx: &mut Context<Self>) -> Self {
        let answers = Answers::of(cx);
        cx.observe(&answers, |_, _, cx| cx.notify()).detach();
        answers.update(cx, |answers, cx| {
            answers.ask_colours(&repository, cx);
            answers.ask_avatars([repository.owner.clone()], cx);
        });
        let mut inbox = Self {
            repository,
            queue: None,
            groups: Vec::new(),
            toggled: HashSet::new(),
            cursor: 0,
            not_dismissed: HashMap::new(),
            loading: Task::ready(()),
            focus: cx.focus_handle(),
            scroll: ScrollHandle::new(),
            reveal: Rc::default(),
        };
        inbox.reload(cx);
        inbox
    }

    pub fn repository(&self) -> &RepositoryName {
        &self.repository
    }

    /// Reads the queue again. The rows on screen stay until it is read.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let queue = Backend::of(cx).queue(&self.repository);
        self.loading = cx.spawn(async move |inbox, cx| {
            let queue = queue.await;
            inbox.update(cx, |inbox, cx| inbox.show(queue, cx)).ok();
        });
    }

    fn show(&mut self, queue: Result<Vec<Standing>, String>, cx: &mut Context<Self>) {
        let standings = queue.as_deref().unwrap_or_default();
        self.groups = grouped(standings);
        let authors: Vec<String> = standings
            .iter()
            .filter_map(|standing| standing.author.clone())
            .collect();
        Answers::of(cx).update(cx, |answers, cx| answers.ask_avatars(authors, cx));
        self.queue = Some(queue);
        cx.notify();
    }

    fn standings(&self) -> &[Standing] {
        match &self.queue {
            Some(Ok(standings)) => standings,
            _ => &[],
        }
    }

    fn is_open(&self, group: Group) -> bool {
        group.starts_closed() == self.toggled.contains(&group)
    }

    /// The pull requests the keyboard moves over, from the top of the screen down.
    fn reachable(&self) -> Vec<usize> {
        self.groups
            .iter()
            .filter(|(group, _)| self.is_open(*group))
            .flat_map(|(_, rows)| rows.iter().copied())
            .collect()
    }

    /// The number of the pull request the keyboard is on.
    fn under_cursor(&self) -> Option<u64> {
        let reachable = self.reachable();
        let row = reachable.get(self.cursor).or(reachable.last())?;
        Some(self.standings()[*row].number)
    }

    fn move_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        let last = self.reachable().len().saturating_sub(1);
        self.cursor = self.cursor.min(last).saturating_add_signed(by).min(last);
        self.reveal.set(true);
        cx.notify();
    }

    /// Fills the cursor's row and, after a keyboard move, scrolls the screen until the row is
    /// `REVEAL_MARGIN` inside its edges.
    ///
    /// The rows are inside their groups, so `ScrollHandle::scroll_to_item`, which finds only
    /// direct children of the scrolled element, cannot reach them.
    fn revealer(&self) -> impl IntoElement + use<> {
        let (scroll, reveal) = (self.scroll.clone(), self.reveal.clone());
        canvas(
            move |row, window, _| {
                if !reveal.take() {
                    return;
                }
                let screen = scroll.bounds();
                let above = (screen.top() + REVEAL_MARGIN - row.top()).max(px(0.));
                let below = (row.bottom() + REVEAL_MARGIN - screen.bottom()).max(px(0.));
                if above > px(0.) || below > px(0.) {
                    let offset = scroll.offset();
                    scroll.set_offset(point(offset.x, (offset.y + above - below).min(px(0.))));
                    // This frame is already laid out with the old offset.
                    window.request_animation_frame();
                }
            },
            |_, (), _, _| {},
        )
        .absolute()
        .size_full()
    }

    fn choose(&mut self, _: &Open, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(number) = self.under_cursor() {
            cx.emit(Chosen(number));
        }
    }

    fn open_on_github(&mut self, _: &OpenOnGitHub, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(number) = self.under_cursor() {
            follow(&self.repository.url(&format!("pull/{number}")), cx);
        }
    }

    /// Removes a lifted hold, and with it the note saying what lifted it.
    fn dismiss(&mut self, number: u64, cx: &mut Context<Self>) {
        let cleared = Backend::of(cx).clear_hold(&self.repository, number);
        cx.spawn(async move |inbox, cx| {
            let cleared = cleared.await;
            inbox.update(cx, |inbox, cx| {
                match cleared {
                    Ok(()) => {
                        inbox.not_dismissed.remove(&number);
                        inbox.reload(cx);
                    }
                    Err(error) => {
                        inbox.not_dismissed.insert(number, error);
                    }
                }
                cx.notify();
            })
        })
        .detach();
    }

    fn header(&self, standings: &[Standing], look: &Look) -> impl IntoElement + use<> {
        let waiting: usize = self
            .groups
            .iter()
            .filter(|(group, _)| group.needs_you())
            .map(|(_, rows)| rows.len())
            .sum();
        let count = standings.len();
        div()
            .pb(px(20.))
            .child(
                div()
                    .text_size(px(22.))
                    .line_height(relative(1.25))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(match waiting {
                        0 => "Nothing is waiting on you".to_owned(),
                        _ => format!("{waiting} waiting on you"),
                    }),
            )
            .child(
                div()
                    .flex()
                    .pt(px(6.))
                    .text_size(px(13.))
                    .text_color(look.muted_foreground)
                    .child(format!("{count} open pull requests, read from\u{a0}"))
                    .child(div().font_family(MONO).child(self.repository.to_string()))
                    .child("."),
            )
    }

    fn group(
        &self,
        group: Group,
        rows: &[usize],
        look: &Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let open = self.is_open(group);
        let under = self.under_cursor();
        let arrow = if open {
            "chevron-down"
        } else {
            "chevron-right"
        };
        let shown = if open { rows } else { &[] };
        let list: Vec<AnyElement> = shown
            .iter()
            .enumerate()
            .map(|(index, &row)| {
                let standing = &self.standings()[row];
                // GPUI clips children to a rectangle, so the rows at the ends are rounded to
                // stay inside the list's border.
                let (first, last) = (index == 0, index + 1 == shown.len());
                let bar = div()
                    .absolute()
                    .top(px(if first { 6. } else { 0. }))
                    .bottom(px(if last { 6. } else { 0. }))
                    .left_0()
                    .w(px(2.))
                    .bg(look.foreground);
                self.row(group, standing, look, cx)
                    .when(!first, |row| row.border_t_1())
                    .when(first, |row| row.rounded_t(px(9.)))
                    .when(last, |row| row.rounded_b(px(9.)))
                    .when(under == Some(standing.number), |row| {
                        row.bg(look.accent.opacity(0.5))
                            .child(bar)
                            .child(self.revealer())
                    })
                    .into_any_element()
            })
            .collect();
        div()
            .child(
                row()
                    .id(group.title())
                    .w_full()
                    .gap(px(8.))
                    .pb(px(6.))
                    .on_click(cx.listener(move |inbox, _, _, cx| {
                        if !inbox.toggled.remove(&group) {
                            inbox.toggled.insert(group);
                        }
                        cx.notify();
                    }))
                    .child(icon(arrow, 12., look.muted_foreground))
                    .child(
                        div()
                            .flex_none()
                            .text_size(px(11.))
                            .font_weight(FontWeight::MEDIUM)
                            .child(group.title().to_uppercase()),
                    )
                    .child(
                        div()
                            .flex_none()
                            .font_family(MONO)
                            .text_size(px(11.))
                            .text_color(look.muted_foreground)
                            .child(rows.len().to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(12.))
                            .line_height(px(16.))
                            .text_color(look.muted_foreground)
                            .child(group.note()),
                    ),
            )
            .when(open, |section| {
                section.child(
                    div()
                        .overflow_hidden()
                        .rounded(px(10.))
                        .border_1()
                        .border_color(look.border)
                        .children(list),
                )
            })
    }

    fn row(
        &self,
        group: Group,
        standing: &Standing,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let number = standing.number;
        let muted = look.muted;
        let github = self.repository.url(&format!("pull/{number}"));
        let waiting_since = group.waiting_since(standing);
        let title = standing
            .title
            .clone()
            .unwrap_or_else(|| format!("#{number}"));
        let hint = match waiting_since {
            Some(at) => format!("waiting since {}", local(at)),
            None => format!("in this state since {}", local(standing.since)),
        };
        let figure = || {
            row()
                .flex_none()
                .justify_end()
                .font_family(MONO)
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(look.muted_foreground)
        };

        row()
            .id(("pull", number))
            .group("row")
            .relative()
            .gap(px(16.))
            .px(px(14.))
            .py(px(10.))
            .border_color(look.border)
            .hover(move |style| style.bg(muted))
            .on_click(cx.listener(move |_, _, _, cx| cx.emit(Chosen(number))))
            .child(
                row()
                    .flex_1()
                    .min_w_0()
                    .gap(px(10.))
                    .child(avatar(standing.author.as_deref(), 22., look, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .truncate()
                                    .text_size(px(14.))
                                    .line_height(px(20.))
                                    .child(title),
                            )
                            .child(self.details(standing, look, cx)),
                    ),
            )
            .child(div().flex_none().w(px(160.)).child(state_mark(
                ("state", number),
                standing.state,
                standing.blocked_on,
                standing.derivation,
                look,
            )))
            .child(
                figure()
                    .w(px(44.))
                    .gap(px(4.))
                    .when(standing.comments > 0, |cell| {
                        cell.child(icon("message-square", 12., look.muted_foreground))
                            .child(standing.comments.to_string())
                    }),
            )
            .child(
                figure()
                    .id(("waited", number))
                    .w(px(48.))
                    .tooltip(tooltip(hint))
                    .child(since(waiting_since.unwrap_or(standing.since), None)),
            )
            .child(
                row()
                    .id(("github", number))
                    .flex_none()
                    .size(px(28.))
                    .justify_center()
                    .rounded(px(4.))
                    .opacity(0.)
                    .group_hover("row", |style| style.opacity(1.))
                    .hover(move |style| style.bg(muted))
                    .tooltip(tooltip("Open on GitHub"))
                    .on_click(move |_, _, cx| {
                        // A click that reached the row would open the pull request here too.
                        cx.stop_propagation();
                        follow(&github, cx);
                    })
                    .child(icon("external-link", 14., look.muted_foreground)),
            )
    }

    /// The line under a title: number, author, hold, last reply, last event and labels.
    fn details(&self, standing: &Standing, look: &Look, cx: &mut Context<Self>) -> Div {
        let answers = Answers::of(cx);
        let labels: Vec<AnyElement> = standing
            .labels
            .iter()
            .take(2)
            .map(|name| {
                let colour = answers.read(cx).colour(&self.repository, name);
                label(name, colour, look).into_any_element()
            })
            .collect();
        let author = standing
            .author
            .clone()
            .unwrap_or_else(|| "author since deleted".to_owned());
        let reply = standing
            .reply
            .as_ref()
            .map(|reply| format!("· {} replied {} ago", reply.by, since(reply.at, None)));
        let last = standing.last_kind.filter(|_| standing.hold.is_none());
        row()
            .min_w_0()
            .gap(px(6.))
            .pt(px(2.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(look.muted_foreground)
            .child(
                div()
                    .flex_none()
                    .font_family(MONO)
                    .child(format!("#{}", standing.number)),
            )
            .child(div().min_w_0().truncate().child(author))
            .children(self.hold_note(standing, look, cx))
            .children(reply.map(|reply| {
                div()
                    .min_w_0()
                    .truncate()
                    .text_color(look.foreground)
                    .child(reply)
            }))
            .children(last.map(|kind| {
                let ago = standing
                    .last_at
                    .map(|at| format!("\u{a0}{} ago", since(at, None)));
                div()
                    .flex()
                    .min_w_0()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .child("· last:\u{a0}")
                    .child(div().font_family(MONO).child(kind.replace('_', " ")))
                    .children(ago)
            }))
            .children(labels)
    }

    /// What a held row waits for, or what lifted its hold and a way to dismiss that.
    fn hold_note(&self, standing: &Standing, look: &Look, cx: &mut Context<Self>) -> Option<Div> {
        let hold = standing.hold.as_ref()?;
        let note = row().flex_none().gap(px(2.)).text_color(look.foreground);
        if on_hold(standing) {
            return Some(note.child(format!("· {}", waiting_for(&hold.until))));
        }
        let number = standing.number;
        let muted = look.muted;
        let (tone, hint) = match self.not_dismissed.get(&number) {
            Some(error) => (look.closed, error.clone()),
            None => (look.muted_foreground, "Dismiss".to_owned()),
        };
        Some(
            note.child(format!("· {}", lifted_by(hold).unwrap_or_default()))
                .child(
                    row()
                        .id(("dismiss", number))
                        .rounded(px(4.))
                        .p(px(2.))
                        .hover(move |style| style.bg(muted))
                        .tooltip(tooltip(hint))
                        .on_click(cx.listener(move |inbox, _, _, cx| {
                            // A click that reached the row would open the pull request.
                            cx.stop_propagation();
                            inbox.dismiss(number, cx);
                        }))
                        .child(icon("x", 12., tone)),
                ),
        )
    }
}

impl Focusable for Inbox {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for Inbox {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *cx.global::<Look>();
        let content = match &self.queue {
            None => div()
                .flex()
                .flex_col()
                .gap(px(1.))
                .children((0..6).map(|_| div().h(px(44.)).bg(look.muted))),
            Some(Err(error)) => div()
                .max_w(px(520.))
                .text_size(px(14.))
                .text_color(look.closed)
                .child(error.clone()),
            Some(Ok(standings)) => div().child(self.header(standings, &look)).child(
                div().flex().flex_col().gap(px(28.)).children(
                    self.groups
                        .iter()
                        .map(|(group, rows)| self.group(*group, rows, &look, cx))
                        .collect::<Vec<_>>(),
                ),
            ),
        };
        div()
            .id("inbox")
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(|inbox, _: &Next, _, cx| inbox.move_cursor(1, cx)))
            .on_action(cx.listener(|inbox, _: &Previous, _, cx| inbox.move_cursor(-1, cx)))
            .on_action(cx.listener(Self::choose))
            .on_action(cx.listener(Self::open_on_github))
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .px(px(32.))
            .py(px(24.))
            .child(div().mx_auto().max_w(px(1088.)).child(content))
    }
}

/// A time in the computer's time zone.
fn local(at: Timestamp) -> String {
    at.to_zoned_datetime(TimeZone::system())
        .strftime("%-m/%-d/%Y, %-I:%M:%S %p")
        .to_string()
}
