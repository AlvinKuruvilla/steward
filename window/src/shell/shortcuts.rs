//! The panel that lists the keyboard shortcuts.

use gpui_kit::base::{Dialog, box_shadow};
use gpui_kit::prelude::*;
use gpui_kit::{App, Context, FocusHandle, FontWeight, KeyBinding, Window, actions, div, px};

use crate::look::{Look, MONO};
use crate::parts::{icon_button, row};

actions!(shortcuts, [Close]);

const CONTEXT: &str = "Shortcuts";

const SHORTCUTS: [(&[&str], &str); 4] = [
    (&["j", "k"], "Move down and up the queue"),
    (&["↵"], "Open the pull request"),
    (&["o"], "Open it on GitHub"),
    (&["?"], "Show this"),
];

pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("?", Close, Some(CONTEXT)),
        KeyBinding::new("escape", Close, Some(CONTEXT)),
    ]);
}

pub struct Shortcuts {
    open: bool,
    focus: FocusHandle,
    /// The focus handle that was focused before the panel opened.
    before: Option<FocusHandle>,
}

impl Shortcuts {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            open: false,
            focus: cx.focus_handle(),
            before: None,
        }
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            self.before = window.focused(cx);
        }
        self.open = true;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        if let Some(before) = self.before.take() {
            window.focus(&before, cx);
        }
        cx.notify();
    }
}

impl Render for Shortcuts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let look = *cx.global::<Look>();
        let key = |key: &&'static str| {
            row()
                .justify_center()
                .min_w(px(20.))
                .rounded(px(4.))
                .border_1()
                .border_color(look.border)
                .bg(look.muted)
                .px(px(4.))
                .font_family(MONO)
                .text_size(px(11.))
                .line_height(px(20.))
                .child(*key)
        };
        let rows = SHORTCUTS.map(|(keys, does)| {
            row()
                .gap(px(12.))
                .child(
                    row()
                        .flex_none()
                        .w(px(64.))
                        .gap(px(4.))
                        .children(keys.iter().map(key)),
                )
                .child(
                    div()
                        .text_size(px(13.))
                        .text_color(look.muted_foreground)
                        .child(does),
                )
        });
        let edge = look.foreground.opacity(0.1);
        let panel = div()
            .key_context(CONTEXT)
            .on_action(cx.listener(|shortcuts, _: &Close, window, cx| shortcuts.close(window, cx)))
            .track_focus(&self.focus)
            .relative()
            .occlude()
            .flex()
            .flex_col()
            .gap(px(16.))
            .w(px(384.))
            .rounded(px(14.))
            .bg(look.sidebar)
            .p(px(16.))
            .text_size(px(14.))
            .line_height(px(20.))
            .shadow(vec![box_shadow(px(0.), px(0.), px(0.), px(1.), edge)])
            .child(
                div()
                    .text_size(px(16.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .child("Keyboard"),
            )
            .child(
                div()
                    .mt(px(-8.))
                    .text_color(look.muted_foreground)
                    .child("The queue is meant to be walked without the mouse."),
            )
            .child(div().flex().flex_col().gap(px(10.)).children(rows))
            .child(
                icon_button("close", "x", "Close", &look)
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .on_click(cx.listener(|shortcuts, _, window, cx| shortcuts.close(window, cx))),
            );
        let shortcuts = cx.entity().downgrade();
        Dialog::new(cx)
            .accessibility_label("Keyboard shortcuts")
            .backdrop(div().size_full().bg(gpui_kit::black().opacity(0.1)))
            .popup(panel)
            .on_open_change(move |_, _, window, cx| {
                let shortcuts = shortcuts.clone();
                window.defer(cx, move |window, cx| {
                    shortcuts
                        .update(cx, |shortcuts, cx| shortcuts.close(window, cx))
                        .ok();
                });
            })
            .into_any_element()
    }
}
