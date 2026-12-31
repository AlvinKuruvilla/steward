//! The page's small elements: rows, icons, buttons, links, rendered comment text, state
//! marks and label chips.

use gpui_kit::base::TextView;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClickEvent, Div, FontWeight, Hsla, SharedString, Stateful, Window, div, px, relative, svg,
};
use steward_core::state::{BlockedOn, Derivation, WorkflowState};

use crate::look::{Look, MONO};

pub fn row() -> Div {
    div().flex().items_center()
}

pub fn icon(name: &str, size: f32, colour: Hsla) -> impl IntoElement + use<> {
    svg()
        .path(format!("icons/{name}.svg"))
        .flex_none()
        .size(px(size))
        .text_color(colour)
}

pub fn button(id: &'static str, look: &Look) -> Stateful<Div> {
    let look = *look;
    row()
        .id(id)
        .flex_none()
        .h(px(24.))
        .gap(px(4.))
        .px(px(8.))
        .rounded(px(8.))
        .border_1()
        .border_color(gpui_kit::transparent_black())
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .hover(move |style| style.bg(look.muted).text_color(look.foreground))
}

pub fn opens(url: String) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, _, cx| follow(&url, cx)
}

/// Follows a web or mail link and ignores any other.
///
/// Links in comments come from strangers. macOS starts any app that has registered a
/// link's scheme, so no other scheme is passed on.
fn follow(url: &str, cx: &App) {
    if ["https://", "http://", "mailto:"]
        .iter()
        .any(|scheme| url.starts_with(scheme))
    {
        cx.open_url(url);
    }
}

pub fn link(id: SharedString, url: String) -> Stateful<Div> {
    div().id(id).cursor_pointer().on_click(opens(url))
}

/// A description, comment, review or note, from the HTML GitHub rendered it to.
pub fn written(id: String, html: &str, look: &Look) -> impl IntoElement + use<> {
    div().text_size(px(14.)).line_height(relative(1.6)).child(
        TextView::html(SharedString::from(id), html.to_owned())
            .style(look.written())
            .on_link_click(|url, _, _, cx| follow(url, cx)),
    )
}

/// A state, followed by who holds the pull request.
///
/// "by rule" or "no evidence" takes the holder's place when no event names one.
pub fn state_mark(
    state: WorkflowState,
    blocked_on: BlockedOn,
    derivation: Derivation,
    look: &Look,
) -> impl IntoElement + use<> {
    let (word, tone) = match state {
        WorkflowState::Draft => ("draft", look.draft),
        WorkflowState::Untriaged => ("untriaged", look.draft),
        WorkflowState::ReviewWait => ("review", look.attention),
        WorkflowState::ReReviewWait => ("re-review", look.attention),
        WorkflowState::ChangesRequested => ("changes", look.closed),
        WorkflowState::Approved => ("approved", look.open),
        WorkflowState::Merged => ("merged", look.merged),
        WorkflowState::Closed => ("closed", look.closed),
    };
    let holder = match (derivation, blocked_on) {
        (Derivation::Unknown, _) => "no evidence",
        (Derivation::Policy, _) => "by rule",
        (Derivation::Event, BlockedOn::Author) => "author",
        (Derivation::Event, BlockedOn::Reviewer) => "reviewer",
        (Derivation::Event, BlockedOn::Merger) => "merger",
        (Derivation::Event, BlockedOn::Nobody) => "nobody",
        (Derivation::Event, BlockedOn::Unknown) => "unknown",
    };
    div()
        .flex()
        .flex_none()
        .items_baseline()
        .gap(px(8.))
        .child(
            div()
                .font_family(MONO)
                .text_size(px(12.))
                .text_color(tone)
                .child(word),
        )
        .child(
            div()
                .text_size(px(11.))
                .text_color(look.muted_foreground)
                .when(derivation == Derivation::Unknown, |holder| {
                    holder.opacity(0.7)
                })
                .child(holder),
        )
}

pub fn label(name: &str, colour: Option<&String>, look: &Look) -> impl IntoElement + use<> {
    let chip = colour.and_then(|hex| look.chip(hex));
    let (text, fill, border) = chip.unwrap_or((
        look.muted_foreground,
        gpui_kit::transparent_black(),
        look.border,
    ));
    div()
        .flex_none()
        .h(px(18.))
        .rounded_full()
        .border_1()
        .border_color(border)
        .bg(fill)
        .px(px(6.))
        .text_size(px(10.))
        .line_height(px(16.))
        .text_color(text)
        .when(chip.is_some(), |chip| chip.font_weight(FontWeight::MEDIUM))
        .child(name.to_owned())
}
