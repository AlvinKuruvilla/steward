//! The list of repositories, under Steward's name and the theme switch.

use gpui_kit::base::box_shadow;
use gpui_kit::prelude::*;
use gpui_kit::{Context, FontWeight, div, px, relative};
use steward::views::Repository;

use super::Shell;
use crate::backend::{Backend, RepositoryName};
use crate::look::{Look, MONO};
use crate::parts::{icon_button, row};
use crate::theme;

impl Shell {
    pub(super) fn sidebar(&self, look: &Look, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let selected = self.selected(cx).map(RepositoryName::from);
        let known = self.repositories.as_deref();
        let items: Vec<_> = known
            .unwrap_or_default()
            .iter()
            .map(|repository| {
                let is_selected = selected.as_ref() == Some(&RepositoryName::from(repository));
                item(repository, is_selected, look, cx)
            })
            .collect();
        let (switch, hint) = if look.dark {
            ("sun", "Switch to light theme")
        } else {
            ("moon", "Switch to dark theme")
        };
        let dark = look.dark;

        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(224.))
            .h_full()
            .gap(px(4.))
            .bg(look.sidebar)
            .px(px(12.))
            .py(px(16.))
            .child(
                row()
                    .gap(px(8.))
                    .px(px(8.))
                    .pt(px(4.))
                    .pb(px(16.))
                    .child(mark(look))
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Steward"),
                    )
                    .child(
                        icon_button("theme", switch, hint, look).on_click(move |_, _, cx| {
                            theme::save(!dark, Backend::of(cx).data());
                            Look::apply(!dark, cx);
                        }),
                    ),
            )
            .child(
                div()
                    .px(px(8.))
                    .pb(px(6.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(look.muted_foreground)
                    .child("REPOSITORIES"),
            )
            .child(div().flex().flex_col().gap(px(1.)).children(items))
            .when(known.is_some_and(<[_]>::is_empty), |sidebar| {
                sidebar.child(
                    div()
                        .px(px(8.))
                        .text_size(px(13.))
                        .line_height(relative(1.625))
                        .text_color(look.muted_foreground)
                        .child(
                            "Nothing synced. Give Steward a repository and it reads the pull \
                             request history into an event log.",
                        ),
                )
            })
    }
}

fn item(
    repository: &Repository,
    selected: bool,
    look: &Look,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    let muted = look.muted;
    let name = RepositoryName::from(repository);
    row()
        .id(name.to_string())
        .h(px(32.))
        .gap(px(8.))
        .rounded(px(8.))
        .px(px(8.))
        .text_size(px(13.))
        .map(|item| {
            if selected {
                item.bg(look.background)
                    .font_weight(FontWeight::MEDIUM)
                    .shadow(vec![
                        box_shadow(px(0.), px(0.), px(0.), px(1.), look.border),
                        box_shadow(
                            px(0.),
                            px(1.),
                            px(2.),
                            px(0.),
                            gpui_kit::black().opacity(0.06),
                        ),
                    ])
            } else {
                item.text_color(look.muted_foreground)
                    .hover(move |style| style.bg(muted))
            }
        })
        .child(div().flex_1().min_w_0().truncate().child(name.name.clone()))
        .when(repository.syncing, |item| {
            item.child(
                div()
                    .font_family(MONO)
                    .text_size(px(11.))
                    .text_color(look.attention)
                    .child(repository.pull_requests_read.to_string()),
            )
        })
        .on_click(cx.listener(move |shell, _, window, cx| {
            shell.select(name.clone(), window, cx);
        }))
}

/// Steward's mark: the rows of an event log, with the one still open drawn as an outline.
///
/// `web/src/components/mark.tsx` draws it in a square of 24. It is three quarters of that.
fn mark(look: &Look) -> impl IntoElement + use<> {
    let bar = |top: f32, width: f32, height: f32| {
        div()
            .absolute()
            .left(px(1.5))
            .top(px(top))
            .w(px(width))
            .h(px(height))
            .rounded(px(1.))
    };
    div()
        .relative()
        .flex_none()
        .size(px(18.))
        .child(bar(3., 15., 3.).bg(look.foreground))
        .child(bar(7.5, 10.5, 3.).bg(look.foreground.opacity(0.55)))
        .child(
            bar(12., 10.5, 4.5)
                .border(px(1.125))
                .border_color(look.foreground.opacity(0.45)),
        )
}
