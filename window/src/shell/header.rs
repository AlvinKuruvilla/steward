//! The bar over the screen: the repository, its last sync, the keyboard shortcuts button and
//! the box to read another repository.

use gpui_kit::base::box_shadow;
use gpui_kit::base::input::Input;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, Context, Focusable, FontWeight, Window, div, px};
use jiff::tz::TimeZone;
use steward::views::Repository;

use super::Shell;
use crate::backend::RepositoryName;
use crate::look::{Look, MONO};
use crate::parts::{avatar, icon_button, row};

impl Shell {
    pub(super) fn header(
        &self,
        look: &Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let selected = self.selected(cx);
        let title = match selected {
            Some(repository) => row()
                .gap(px(8.))
                .child(avatar(Some(&repository.owner), 18., look, cx))
                .child(RepositoryName::from(repository).to_string()),
            None => row().child("Steward"),
        };
        let said = match (&self.problem, selected) {
            (Some(problem), _) => Some(failure(problem, look)),
            (None, Some(repository)) => sync_state(repository, look),
            (None, None) => None,
        };
        row()
            .flex_none()
            .h(px(52.))
            .justify_between()
            .gap(px(24.))
            .border_b_1()
            .border_color(look.border)
            .px(px(24.))
            .child(
                row()
                    .min_w_0()
                    .gap(px(12.))
                    .child(title.flex_none().font_family(MONO).text_size(px(13.)))
                    .children(said),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(4.))
                    .child(
                        icon_button("shortcuts", "keyboard", "Keyboard shortcuts (?)", look)
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell
                                    .shortcuts
                                    .update(cx, |shortcuts, cx| shortcuts.open(window, cx));
                            })),
                    )
                    .child(self.reader(look, window, cx)),
            )
    }

    /// The box that names a repository, and the button that reads it.
    fn reader(
        &self,
        look: &Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let focused = self.to_read.focus_handle(cx).is_focused(window);
        let empty = self.to_read.read(cx).value().trim().is_empty();
        let hovered = look.foreground.opacity(0.8);
        row()
            .gap(px(8.))
            .children(
                self.not_started
                    .as_ref()
                    .map(|problem| failure(problem, look)),
            )
            .child(
                row()
                    .h(px(32.))
                    .w(px(208.))
                    .rounded(px(10.))
                    .border_1()
                    .border_color(if focused { look.ring } else { look.input })
                    // Opaque, because the ring is a shadow, so a translucent fill would let it
                    // show through.
                    .bg(look.background.blend(look.button))
                    .when(focused, |field| {
                        let ring = look.ring.opacity(0.5);
                        field.shadow(vec![box_shadow(px(0.), px(0.), px(0.), px(3.), ring)])
                    })
                    .px(px(10.))
                    .font_family(MONO)
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .child(Input::new(&self.to_read)),
            )
            .child(
                row()
                    .id("read")
                    .h(px(28.))
                    .rounded(px(8.))
                    .bg(look.foreground)
                    .px(px(10.))
                    .text_size(px(12.8))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(look.background)
                    .map(|button| {
                        if empty {
                            return button.opacity(0.5);
                        }
                        button
                            .hover(move |style| style.bg(hovered))
                            .on_click(cx.listener(|shell, _, window, cx| {
                                shell.read_typed(window, cx);
                            }))
                    })
                    .child("Read"),
            )
    }
}

fn failure(problem: &str, look: &Look) -> AnyElement {
    div()
        .min_w_0()
        .truncate()
        .text_size(px(12.))
        .text_color(look.closed)
        .child(problem.to_owned())
        .into_any_element()
}

fn sync_state(repository: &Repository, look: &Look) -> Option<AnyElement> {
    if let Some(error) = &repository.sync_error {
        return Some(failure(error, look));
    }
    let line = row()
        .flex_none()
        .gap(px(6.))
        .text_size(px(12.))
        .text_color(look.muted_foreground);
    if repository.syncing {
        let read = div()
            .font_family(MONO)
            .text_color(look.foreground)
            .child(repository.pull_requests_read.to_string());
        return Some(
            line.child(div().size(px(6.)).rounded_full().bg(look.attention))
                .child("reading")
                .child(read)
                .child("pull requests")
                .into_any_element(),
        );
    }
    let at = repository.last_sync?.to_zoned_datetime(TimeZone::system());
    Some(
        line.child(at.strftime("synced %b %-d, %I:%M %p").to_string())
            .into_any_element(),
    )
}
