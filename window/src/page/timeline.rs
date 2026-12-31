//! The timeline: each run of events on a line, with what people wrote under it.

use std::collections::{BTreeMap, HashMap};

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Div, FontWeight, SharedString, div, linear_color_stop, linear_gradient,
    px, relative,
};
use steward::github::{Conversation, Note, Reference, Text};
use steward::views::{Episode, Moment};

use super::Page;
use crate::events::{Entry, first_words, says, since};
use crate::look::{Look, MONO};
use crate::parts::{avatar, icon, link, row, state_mark, written};

impl Page {
    pub(super) fn timeline(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = look.muted;
        let foreground = look.foreground;
        let error = match &self.conversation {
            Some(Err(error)) => Some(format!("Comments could not be loaded. {error}")),
            _ => None,
        };
        let lines: Vec<AnyElement> = self
            .entries
            .iter()
            .enumerate()
            .map(|(index, entry)| match entry {
                Entry::Episode(episode) => {
                    state_change(*episode, &self.pull.episodes[*episode], look).into_any_element()
                }
                Entry::Run(run) => self.line(index, run, look, cx).into_any_element(),
            })
            .collect();

        div()
            .flex_1()
            .min_w_0()
            .children(error.map(|error| {
                div()
                    .pb(px(16.))
                    .text_size(px(13.))
                    .text_color(look.closed)
                    .child(error)
            }))
            .child(
                row().justify_end().pb(px(4.)).child(
                    div()
                        .id("collapse")
                        .rounded(px(8.))
                        .px(px(6.))
                        .py(px(2.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(look.muted_foreground)
                        .hover(move |style| style.bg(muted).text_color(foreground))
                        .on_click(cx.listener(|page, _, _, cx| {
                            page.collapsed = !page.collapsed;
                            page.toggled.clear();
                            cx.notify();
                        }))
                        .child(if self.collapsed {
                            "Expand comments"
                        } else {
                            "Collapse comments"
                        }),
                ),
            )
            .child(
                div()
                    .relative()
                    .child(
                        div()
                            .absolute()
                            .top(px(12.))
                            .bottom(px(12.))
                            .left(px(11.))
                            .w(px(1.))
                            .bg(look.border),
                    )
                    .children(lines),
            )
            .children(self.unread().map(|notice| {
                div()
                    .pt(px(12.))
                    .pl(px(36.))
                    .text_size(px(13.))
                    .text_color(look.muted_foreground)
                    .child(notice)
            }))
    }

    /// Says how many comments and reviews on GitHub the last sync did not read.
    fn unread(&self) -> Option<String> {
        let Some(Ok(conversation)) = &self.conversation else {
            return None;
        };
        let events = &self.pull.events;
        let count = conversation
            .texts
            .keys()
            .filter(|id| events.iter().all(|event| event.id != **id))
            .count();
        match count {
            0 => None,
            1 => Some(
                "1 newer comment is on GitHub. Read the repository again to add it.".to_owned(),
            ),
            _ => Some(format!(
                "{count} newer comments are on GitHub. Read the repository again to add them."
            )),
        }
    }

    /// Consecutive events of one kind by one account, on one line, with what was written.
    fn line(
        &self,
        index: usize,
        run: &[usize],
        look: &Look,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let run: Vec<&Moment> = run.iter().map(|&event| &self.pull.events[event]).collect();
        let last = run[run.len() - 1];
        let has_text = matches!(last.kind, "comment" | "review" | "opened");
        let spoken = has_text && !last.actor_is_bot;
        // A bot's comment is mostly a status notice, so it waits for a click.
        let open = (spoken && !self.collapsed) != self.toggled.contains(&index);

        let failed = matches!(self.conversation, Some(Err(_)));
        let conversation = match &self.conversation {
            Some(Ok(conversation)) => Some(conversation),
            _ => None,
        };
        // An empty review or description has nothing to open. A comment missing from the
        // texts still opens, to say it was deleted.
        let opens = has_text
            && !failed
            && run.iter().any(|event| {
                event.kind == "comment"
                    || conversation.is_none_or(|answer| answer.texts.contains_key(&event.id))
            });
        let mentions: Vec<&Reference> = run
            .iter()
            .filter_map(|event| conversation?.references.get(&event.id))
            .collect();

        let heading = self.heading(&run, spoken, !mentions.is_empty(), look);
        let heading = if opens {
            let text = conversation.and_then(|answer| answer.texts.get(&last.id));
            let arrow = if open {
                "chevron-down"
            } else {
                "chevron-right"
            };
            row()
                .id(("line", index))
                .w_full()
                .min_w_0()
                .gap(px(8.))
                .on_click(cx.listener(move |page, _, _, cx| {
                    if !page.toggled.remove(&index) {
                        page.toggled.insert(index);
                    }
                    cx.notify();
                }))
                .child(heading.flex_none())
                .child(icon(arrow, 12., look.muted_foreground))
                .when(!open, |line| {
                    line.child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(px(13.))
                            .text_color(look.muted_foreground)
                            .children(self.previews.get(&last.id).cloned()),
                    )
                    .children(text.and_then(|text| reacted(&text.reactions, look)))
                })
                .into_any_element()
        } else {
            heading.into_any_element()
        };

        let repository = self.subject.repository.to_string();
        let body: Vec<AnyElement> = if opens && open {
            run.iter()
                .filter_map(|event| self.body(event, conversation, look, cx))
                .collect()
        } else {
            Vec::new()
        };
        let (padding, size, colour, mark) = if spoken {
            let avatar = avatar(last.actor.as_deref(), 22., look, cx);
            (10., 14., look.foreground, avatar)
        } else {
            let mark = icon(event_icon(last.kind), 14., look.muted_foreground);
            (6., 13., look.muted_foreground, mark.into_any_element())
        };

        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .py(px(padding))
            .child(
                row()
                    .flex_none()
                    .justify_center()
                    .w(px(24.))
                    .py(px(2.))
                    .bg(look.background)
                    .child(mark),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .line_height(relative(1.625))
                    .text_size(px(size))
                    .text_color(colour)
                    .child(heading)
                    .children(
                        mentions
                            .into_iter()
                            .map(|reference| mention(reference, &repository, look)),
                    )
                    .children(body),
            )
            .child(
                div()
                    .flex_none()
                    .pt(px(4.))
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(look.muted_foreground)
                    .child(format!("{} ago", since(last.occurred_at, None))),
            )
    }

    /// Who did it, and what happened.
    fn heading(&self, run: &[&Moment], spoken: bool, mentions: bool, look: &Look) -> Div {
        let last = run[run.len() - 1];
        let foreground = look.foreground;
        let words = if mentions {
            "mentioned this pull request".to_owned()
        } else {
            says(run)
        };
        let (name, words) = match last.actor.clone() {
            Some(actor) if spoken => (Some(actor), words),
            // One string, so that a long one wraps under its own start.
            Some(actor) => (None, format!("{actor} {words}")),
            None => (None, words),
        };
        row()
            .min_w_0()
            .children(name.map(|name| div().mr(px(4.)).font_weight(FontWeight::MEDIUM).child(name)))
            .when(spoken && last.actor_is_maintainer, |heading| {
                heading.child(
                    div()
                        .ml(px(2.))
                        .mr(px(4.))
                        .rounded(px(8.))
                        .border_1()
                        .border_color(look.border)
                        .px(px(6.))
                        .py(px(1.))
                        .text_size(px(11.))
                        .line_height(px(14.))
                        .text_color(look.muted_foreground)
                        .child("maintainer"),
                )
            })
            .child(div().min_w_0().child(words))
            .when(last.kind == "commit", |heading| {
                heading.children(
                    run[run.len().saturating_sub(3)..]
                        .iter()
                        .filter_map(|event| event.payload.get("oid")?.as_str())
                        .map(|oid| {
                            let url = self.subject.repository.url(&format!("commit/{oid}"));
                            link(oid.to_owned().into(), url)
                                .ml(px(8.))
                                .font_family(MONO)
                                .text_size(px(12.))
                                .hover(move |style| style.text_color(foreground).underline())
                                .child(oid.chars().take(7).collect::<String>())
                        }),
                )
            })
    }

    /// The text of a description, comment or review, with a review's notes.
    fn body(
        &self,
        event: &Moment,
        conversation: Option<&Conversation>,
        look: &Look,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let Some(conversation) = conversation else {
            return Some(
                div()
                    .mt(px(8.))
                    .h(px(16.))
                    .w(relative(2. / 3.))
                    .rounded(px(8.))
                    .bg(look.muted)
                    .into_any_element(),
            );
        };
        let Some(text) = conversation.texts.get(&event.id) else {
            // Empty reviews and descriptions are left out of the texts, but comments never
            // are, so GitHub no longer has this one.
            return (event.kind == "comment").then(|| {
                div()
                    .pt(px(4.))
                    .text_size(px(13.))
                    .text_color(look.muted_foreground)
                    .child("Deleted from GitHub since it was read.")
                    .into_any_element()
            });
        };
        let Text {
            html,
            reactions,
            notes,
            ..
        } = text;

        // Descriptions run to several screens, which would push the replies out of view.
        // 1500 characters of HTML is an arbitrary cut, about two paragraphs.
        let long = event.kind == "opened" && html.len() > 1500;
        let cut = long && !self.whole_description;
        let foreground = look.foreground;
        Some(
            div()
                .pt(px(6.))
                .child(
                    div()
                        .relative()
                        .when(cut, |text| text.max_h(px(240.)).overflow_hidden())
                        .child(written(event.id.clone(), html, look))
                        .when(cut, |text| {
                            // GPUI has no masks. This paints the page's own colour over
                            // the last 40%, which looks the same on a flat background.
                            text.child(div().absolute().bottom_0().left_0().w_full().h(px(96.)).bg(
                                linear_gradient(
                                    180.,
                                    linear_color_stop(look.background.opacity(0.), 0.),
                                    linear_color_stop(look.background, 1.),
                                ),
                            ))
                        }),
                )
                .children(reacted(reactions, look).map(|chips| chips.pt(px(8.))))
                .when(long, |text| {
                    text.child(
                        row().pt(px(6.)).child(
                            div()
                                .id("whole")
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .text_color(look.muted_foreground)
                                .underline()
                                .text_decoration_color(look.border)
                                .hover(move |style| style.text_color(foreground))
                                .on_click(cx.listener(|page, _, _, cx| {
                                    page.whole_description = !page.whole_description;
                                    cx.notify();
                                }))
                                .child(if cut {
                                    "Show the whole description"
                                } else {
                                    "Show less"
                                }),
                        ),
                    )
                })
                .children(notes.iter().map(|each| note(each, look)))
                .into_any_element(),
        )
    }
}

/// GitHub's eight reactions, in the order GitHub shows them.
const EMOJI: [(&str, &str); 8] = [
    ("+1", "👍"),
    ("-1", "👎"),
    ("laugh", "😄"),
    ("hooray", "🎉"),
    ("confused", "😕"),
    ("heart", "❤️"),
    ("rocket", "🚀"),
    ("eyes", "👀"),
];

fn note(note: &Note, look: &Look) -> impl IntoElement + use<> {
    let foreground = look.foreground;
    let place = match note.line {
        Some(line) => format!("{}:{line}", note.path),
        None => note.path.clone(),
    };
    div()
        .mt(px(12.))
        .border_l_2()
        .border_color(look.border)
        .pl(px(14.))
        .child(
            link(note.url.clone().into(), note.url.clone())
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(look.muted_foreground)
                .hover(move |style| style.text_color(foreground).underline())
                .child(place),
        )
        .child(written(format!("{}:text", note.url), &note.html, look))
        .children(reacted(&note.reactions, look).map(|chips| chips.pt(px(8.))))
}

fn reacted(reactions: &BTreeMap<String, u64>, look: &Look) -> Option<Div> {
    let left: Vec<_> = EMOJI
        .iter()
        .filter_map(|(name, symbol)| Some((*symbol, reactions.get(*name)?)))
        .collect();
    if left.is_empty() {
        return None;
    }
    let chips = left.into_iter().map(|(symbol, count)| {
        row()
            .gap(px(4.))
            .rounded_full()
            .border_1()
            .border_color(look.border)
            .px(px(8.))
            .py(px(1.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(look.muted_foreground)
            .child(symbol)
            .child(div().font_family(MONO).child(count.to_string()))
    });
    Some(row().flex_none().gap(px(6.)).children(chips))
}

/// An issue or pull request that mentions the one on screen.
fn mention(reference: &Reference, repository: &str, look: &Look) -> impl IntoElement + use<> {
    let (mark, tone) = match reference.state.as_str() {
        "open" if reference.is_pull_request => ("git-pull-request", look.open),
        "open" => ("circle-dot", look.open),
        "draft" => ("git-pull-request-draft", look.draft),
        "merged" => ("git-merge", look.merged),
        "closed" => ("git-pull-request-closed", look.closed),
        "completed" => ("circle-check", look.merged),
        _ => ("circle-slash", look.draft),
    };
    let place = if reference.repository == repository {
        format!("#{}", reference.number)
    } else {
        format!("{}#{}", reference.repository, reference.number)
    };
    link(reference.url.clone().into(), reference.url.clone())
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(8.))
        .pt(px(4.))
        .text_size(px(14.))
        .text_color(look.foreground)
        .child(icon(mark, 14., tone))
        .child(div().min_w_0().truncate().child(reference.title.clone()))
        .child(
            div()
                .flex_none()
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(look.muted_foreground)
                .child(place),
        )
}

fn event_icon(kind: &str) -> &'static str {
    match kind {
        "comment" => "message-square",
        "commit" => "git-commit-horizontal",
        "force_pushed" => "upload",
        "labeled" | "unlabeled" => "tag",
        "cross_referenced" => "link-2",
        "renamed" => "pencil",
        "review_requested" | "review_request_removed" | "review_dismissed" => "eye",
        "convert_to_draft" => "git-pull-request-draft",
        "merged" => "git-merge",
        "closed" => "git-pull-request-closed",
        "reopened" => "rotate-ccw",
        "assigned" | "unassigned" => "user-round",
        _ => "circle-dot",
    }
}

fn state_change(id: usize, episode: &Episode, look: &Look) -> impl IntoElement + use<> {
    let spent = match episode.end {
        Some(end) => format!("for {}", since(episode.start, Some(end))),
        None => format!("{} so far", since(episode.start, None)),
    };
    row()
        .gap(px(12.))
        .py(px(8.))
        .child(
            row()
                .flex_none()
                .justify_center()
                .w(px(24.))
                .py(px(4.))
                .bg(look.background)
                .child(div().size(px(8.)).rounded_full().bg(look.foreground)),
        )
        .child(state_mark(
            ("state", id),
            episode.state,
            episode.blocked_on,
            episode.derivation,
            look,
        ))
        .child(div().flex_1().h(px(1.)).bg(look.border))
        .child(
            div()
                .font_family(MONO)
                .text_size(px(11.))
                .text_color(look.muted_foreground)
                .child(spent),
        )
}

pub fn previews(conversation: &Conversation) -> HashMap<String, SharedString> {
    conversation
        .texts
        .iter()
        .map(|(id, text)| {
            let html = match text.notes.first() {
                Some(note) if text.html.is_empty() => &note.html,
                _ => &text.html,
            };
            (id.clone(), first_words(html).into())
        })
        .collect()
}
