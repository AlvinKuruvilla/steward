//! Who a pull request waits on, in a sentence, and how long each holder has had it.

use gpui_kit::prelude::*;
use gpui_kit::{FontWeight, div, px, relative};
use steward::views::{Episode, Standing};
use steward_core::state::{BlockedOn, Derivation, WorkflowState};

use crate::events::{shown, since};
use crate::look::Look;
use crate::parts::state_mark;

/// Who a pull request waits on, for how long, and why.
pub fn verdict(standing: &Standing, look: &Look) -> impl IntoElement + use<> {
    let ago = since(standing.since, None);
    let spent = if standing.state.is_finished() {
        format!("{ago} ago")
    } else {
        format!("for {ago}")
    };
    let why = [replies(standing), because(standing)]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" ");
    div()
        .rounded(px(10.))
        .border_1()
        .border_color(look.border)
        .bg(look.sidebar)
        .px(px(20.))
        .py(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(24.))
                .child(
                    div()
                        .flex()
                        .items_baseline()
                        .gap(px(4.))
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(headline(standing)),
                        )
                        .child(div().text_color(look.muted_foreground).child(spent)),
                )
                .child(state_mark(
                    "verdict",
                    standing.state,
                    standing.blocked_on,
                    standing.derivation,
                    look,
                )),
        )
        .when(!why.is_empty(), |verdict| {
            verdict.child(
                div()
                    .pt(px(6.))
                    .text_size(px(13.))
                    .line_height(relative(1.625))
                    .text_color(look.muted_foreground)
                    .child(why),
            )
        })
}

fn headline(standing: &Standing) -> &'static str {
    match (standing.state, standing.blocked_on) {
        (WorkflowState::Merged, _) => "Merged",
        (WorkflowState::Closed, _) => "Closed without merging",
        (WorkflowState::Draft, _) => "Draft, with the author",
        (WorkflowState::ChangesRequested, _) => "Waiting on the author to make changes",
        (WorkflowState::ReReviewWait, _) => "Waiting on another review",
        (WorkflowState::Approved, _) => "Approved and waiting to be merged",
        (WorkflowState::ReviewWait, _) | (WorkflowState::Untriaged, BlockedOn::Reviewer) => {
            "Waiting on a review"
        }
        (WorkflowState::Untriaged, BlockedOn::Nobody) => "Open, and nobody holds it",
        (WorkflowState::Untriaged, _) => "Open, with no reviewer",
    }
}

fn replies(standing: &Standing) -> Option<String> {
    if !standing.maintainers_known || standing.state.is_finished() {
        return None;
    }
    let Some(reply) = &standing.reply else {
        return Some("No maintainer has replied yet.".to_owned());
    };
    let replied = format!("{} replied {} ago", reply.by, since(reply.at, None));
    let author = standing.author.as_deref().unwrap_or("the author");
    Some(match reply.author_active_at {
        Some(at) => format!(
            "{replied}, and {author} was active after that, {} ago.",
            since(at, None)
        ),
        None => format!("{replied}. Nothing from {author} since."),
    })
}

fn because(standing: &Standing) -> Option<String> {
    let why = match standing.derivation {
        Derivation::Unknown => {
            "Nobody was asked to review it, and no rule in steward.toml covers it."
        }
        Derivation::Policy => {
            "Nobody was asked to review it, so your rule in steward.toml decides who holds it."
        }
        Derivation::Event => return None,
    };
    Some(why.to_owned())
}

/// How long each holder has held the pull request, longest first.
pub fn waits(episodes: &[Episode]) -> Vec<(&'static str, String)> {
    let mut spent: Vec<(&'static str, i64)> = Vec::new();
    for episode in episodes {
        // A finished pull request waits on nobody, however long ago it finished.
        if episode.state.is_finished() {
            continue;
        }
        let holder = match episode.blocked_on {
            BlockedOn::Author => "The author",
            BlockedOn::Reviewer => "A reviewer",
            BlockedOn::Merger => "A merge",
            BlockedOn::Nobody => "Nobody",
            BlockedOn::Unknown => "Unknown",
        };
        let end = episode.end.unwrap_or_else(jiff::Timestamp::now);
        let held = end.as_second() - episode.start.as_second();
        match spent.iter_mut().find(|(name, _)| *name == holder) {
            Some((_, total)) => *total += held,
            None => spent.push((holder, held)),
        }
    }
    spent.sort_by_key(|(_, held)| -held);
    spent
        .into_iter()
        .map(|(holder, held)| (holder, shown(held)))
        .collect()
}
