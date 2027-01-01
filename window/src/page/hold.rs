//! The hold on a pull request, or the form that places one.
//!
//! Sizes and spacing are those of `web/src/components/hold.tsx`.

mod form;

use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, FocusHandle, Stateful, Task, Window, div, px};
use steward::views::Held;

use self::form::{Done, Form};
use super::Subject;
use crate::backend::Backend;
use crate::events::since;
use crate::holds::{lifted_by, waiting_for};
use crate::look::Look;
use crate::parts::{button, failure, row};

pub struct Hold {
    subject: Subject,
    held: Option<Held>,
    /// The logins to suggest when waiting for a reply.
    people: Vec<String>,
    form: Option<Entity<Form>>,
    /// The focus handle that was focused before the form opened.
    before: Option<FocusHandle>,
    /// Set while the hold is being removed.
    removing: Option<Task<()>>,
    /// Why the hold could not be removed.
    problem: Option<String>,
}

impl Hold {
    pub fn new(subject: Subject, held: Option<Held>, people: Vec<String>) -> Self {
        Self {
            subject,
            held,
            people,
            form: None,
            before: None,
            removing: None,
            problem: None,
        }
    }

    fn open_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.before = window.focused(cx);
        let (subject, people) = (self.subject.clone(), self.people.clone());
        let form = cx.new(|cx| Form::new(subject, people, window, cx));
        cx.subscribe_in(&form, window, |hold, _, done: &Done, window, cx| {
            if let Done::Placed(held) = done {
                hold.held = Some(held.clone());
            }
            hold.form = None;
            // Keyboard shortcuts need a focused element on screen, so restore the earlier
            // focus because the focused text box goes away with the form.
            if let Some(before) = hold.before.take() {
                window.focus(&before, cx);
            }
            cx.notify();
        })
        .detach();
        self.form = Some(form);
        cx.notify();
    }

    fn remove(&mut self, cx: &mut Context<Self>) {
        let Subject { repository, number } = &self.subject;
        let removed = Backend::of(cx).clear_hold(repository, *number);
        self.problem = None;
        self.removing = Some(cx.spawn(async move |hold, cx| {
            let removed = removed.await;
            hold.update(cx, |hold, cx| {
                hold.removing = None;
                match removed {
                    Ok(()) => hold.held = None,
                    Err(error) => hold.problem = Some(error),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn placed(&self, held: &Held, look: &Look, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let until = waiting_for(&held.until);
        let (said, more, action) = match lifted_by(held) {
            Some(lifted) => (lifted, format!(", which ended the hold {until}"), "Dismiss"),
            None => (
                format!("On hold {until}"),
                format!(", placed {} ago", since(held.placed_at, None)),
                "Remove hold",
            ),
        };
        let idle = self.removing.is_none();
        row()
            .justify_between()
            .gap(px(16.))
            .text_size(px(13.))
            .line_height(px(20.))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .min_w_0()
                    .child(said)
                    .child(div().text_color(look.muted_foreground).child(more)),
            )
            .child(
                row()
                    .flex_none()
                    .gap(px(8.))
                    .children(self.problem.as_ref().map(|problem| failure(problem, look)))
                    .child(
                        outlined("remove-hold", look)
                            .when(idle, |button| {
                                button.on_click(cx.listener(|hold, _, _, cx| hold.remove(cx)))
                            })
                            .when(!idle, |button| button.opacity(0.5))
                            .child(action),
                    ),
            )
    }
}

fn outlined(id: &'static str, look: &Look) -> Stateful<Div> {
    button(id, look)
        .border_color(look.button_border)
        .bg(look.button)
}

impl Render for Hold {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *cx.global::<Look>();
        if let Some(held) = &self.held {
            return self.placed(held, &look, cx).into_any_element();
        }
        if let Some(form) = &self.form {
            return form.clone().into_any_element();
        }
        row()
            .child(
                outlined("hold", &look)
                    .on_click(cx.listener(|hold, _, window, cx| hold.open_form(window, cx)))
                    .child("Hold"),
            )
            .into_any_element()
    }
}
