//! The small elements the screens share: rows, icons, buttons, text boxes, errors, tooltips,
//! links, avatars, rendered comment text, state marks and label chips.

use gpui_kit::base::input::{Input, InputState};
use gpui_kit::base::{TextView, box_shadow};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, AnyView, App, ClickEvent, Context, Div, ElementId, Entity, Focusable, FontWeight,
    Hsla, SharedString, Stateful, Window, div, img, px, relative, svg,
};
use steward_core::state::{BlockedOn, Derivation, WorkflowState};

use crate::answers::Answers;
use crate::look::{Look, MONO, SANS};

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

/// The button that submits a form.
pub fn filled_button(id: &'static str, enabled: bool, look: &Look) -> Stateful<Div> {
    let hovered = look.foreground.opacity(0.8);
    row()
        .id(id)
        .flex_none()
        .h(px(28.))
        .rounded(px(8.))
        .bg(look.foreground)
        .px(px(10.))
        .text_size(px(12.8))
        .font_weight(FontWeight::MEDIUM)
        .text_color(look.background)
        .map(|button| {
            if enabled {
                button.hover(move |style| style.bg(hovered))
            } else {
                button.opacity(0.5)
            }
        })
}

/// The border and fill of a control, with a ring around it while `ringed`.
pub fn control(ringed: bool, look: &Look) -> Div {
    row()
        .flex_none()
        .border_1()
        .border_color(if ringed { look.ring } else { look.input })
        // Opaque, because the ring is a shadow, so a translucent fill would let it show
        // through.
        .bg(look.background.blend(look.button))
        .when(ringed, |control| {
            let ring = look.ring.opacity(0.5);
            control.shadow(vec![box_shadow(px(0.), px(0.), px(0.), px(3.), ring)])
        })
}

/// A text box in the monospaced font. Callers set its size and its text's.
pub fn text_box(input: &Entity<InputState>, look: &Look, window: &Window, cx: &App) -> Div {
    control(input.focus_handle(cx).is_focused(window), look)
        .rounded(px(10.))
        .px(px(10.))
        .font_family(MONO)
        .child(Input::new(input))
}

pub fn failure(problem: &str, look: &Look) -> AnyElement {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(12.))
        .text_color(look.closed)
        .child(problem.to_owned())
        .into_any_element()
}

/// A square button with only an icon, which `hint` explains.
pub fn icon_button(
    id: impl Into<ElementId>,
    name: &str,
    hint: impl Into<SharedString> + 'static,
    look: &Look,
) -> Stateful<Div> {
    let muted = look.muted;
    row()
        .id(id)
        .flex_none()
        .size(px(28.))
        .justify_center()
        .rounded(px(8.))
        .hover(move |style| style.bg(muted))
        .tooltip(tooltip(hint))
        .child(icon(name, 16., look.muted_foreground))
}

struct Hint(SharedString);

impl Render for Hint {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = cx.global::<Look>();
        div()
            .max_w(px(320.))
            .rounded(px(8.))
            .bg(look.foreground)
            .px(px(12.))
            .py(px(6.))
            .font_family(SANS)
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(look.background)
            .child(self.0.clone())
    }
}

/// What `.tooltip` takes, to show a line of text.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView {
    let text = text.into();
    move |_, cx| cx.new(|_| Hint(text.clone())).into()
}

/// An account's picture, or its initial while there is none.
pub fn avatar(login: Option<&str>, size: f32, look: &Look, cx: &App) -> AnyElement {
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
    let answers = Answers::of(cx);
    match login.and_then(|login| answers.read(cx).avatar(login)) {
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

pub fn opens(url: String) -> impl Fn(&ClickEvent, &mut Window, &mut App) {
    move |_, _, cx| follow(&url, cx)
}

/// Follows a web or mail link and ignores any other.
///
/// Links in comments come from strangers. macOS starts any app that has registered a
/// link's scheme, so no other scheme is passed on.
pub fn follow(url: &str, cx: &App) {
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
    id: impl Into<ElementId>,
    state: WorkflowState,
    blocked_on: BlockedOn,
    derivation: Derivation,
    look: &Look,
) -> impl IntoElement {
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
    let because = match derivation {
        Derivation::Event => "Derived from GitHub events alone.",
        Derivation::Policy => "Needed a rule from steward.toml.",
        Derivation::Unknown => "No event and no rule says who holds this.",
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_baseline()
        .gap(px(8.))
        .tooltip(tooltip(because))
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
