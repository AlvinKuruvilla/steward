//! The form that places a hold: a kind of condition, and the version, pull request or login
//! it names.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::actions::{SelectDown, SelectUp};
use gpui_kit::base::input::{Enter, Escape, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::base::{Popup, Select, box_shadow};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Bounds, Context, Entity, EventEmitter, FocusHandle, Pixels, ScrollHandle, Stateful,
    Task, Window, div, px,
};
use steward::views::{Held, Until};

use crate::backend::Backend;
use crate::look::{Look, MONO};
use crate::page::Subject;
use crate::parts::{avatar, button, control, failure, filled_button, icon, row, text_box};

/// The width of the two controls and of the lists under them.
const WIDTH: Pixels = px(192.);

pub enum Done {
    Placed(Held),
    Cancelled,
}

impl EventEmitter<Done> for Form {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Version,
    Pull,
    Reply,
}

impl Kind {
    const ALL: [Self; 3] = [Self::Version, Self::Pull, Self::Reply];

    /// Follows "Hold until".
    fn label(self) -> &'static str {
        match self {
            Self::Version => "a version is tagged",
            Self::Pull => "a pull request closes",
            Self::Reply => "a person replies",
        }
    }

    fn example(self) -> &'static str {
        match self {
            Self::Version => "0.6.0",
            Self::Pull => "784",
            Self::Reply => "login",
        }
    }

    /// The condition typed so far, or `None` while it is incomplete.
    ///
    /// Whether the version, pull request or person exists is checked when the hold is placed.
    fn condition(self, typed: &str) -> Option<Until> {
        let typed = typed.trim();
        let without = |sign| typed.strip_prefix(sign).unwrap_or(typed);
        match self {
            Self::Version => Some(typed)
                .filter(|version| !version.is_empty())
                .map(|version| Until::Version {
                    version: version.to_owned(),
                }),
            Self::Pull => without('#')
                .parse()
                .ok()
                .filter(|number| *number > 0)
                .map(|number| Until::Pull { number }),
            Self::Reply => Some(without('@'))
                .filter(|login| !login.is_empty())
                .map(|login| Until::Reply {
                    login: login.to_owned(),
                }),
        }
    }
}

/// The people whose login contains what is typed. None once a whole login is typed.
fn suggested(people: &[String], typed: &str) -> Vec<String> {
    let typed = typed.trim().trim_start_matches('@').to_lowercase();
    if people.iter().any(|login| login.to_lowercase() == typed) {
        return Vec::new();
    }
    people
        .iter()
        .filter(|login| login.to_lowercase().contains(&typed))
        .cloned()
        .collect()
}

/// A list that opens under a control.
struct Menu {
    open: bool,
    /// The item Enter chooses.
    marked: Option<usize>,
    /// Where the control is, in the window.
    control: Rc<Cell<Bounds<Pixels>>>,
    scroll: ScrollHandle,
}

impl Menu {
    fn closed() -> Self {
        Self {
            open: false,
            marked: None,
            control: Rc::default(),
            scroll: ScrollHandle::new(),
        }
    }

    /// Marks the next item, or the one before. With none marked, it marks the first or the
    /// last.
    fn step(&mut self, down: bool, items: usize) {
        let Some(last) = items.checked_sub(1) else {
            return;
        };
        let marked = match (self.marked, down) {
            (None, true) => 0,
            (None, false) => last,
            (Some(at), true) => (at + 1).min(last),
            (Some(at), false) => at.saturating_sub(1),
        };
        self.marked = Some(marked);
        self.scroll.scroll_to_item(marked);
    }
}

pub struct Form {
    subject: Subject,
    /// The logins to suggest when waiting for a reply.
    people: Vec<String>,
    kind: Kind,
    kinds: Menu,
    /// Focuses the control that opens `kinds`.
    kind_focus: FocusHandle,
    typed: Entity<InputState>,
    logins: Menu,
    /// Set while the hold is being placed.
    placing: Option<Task<()>>,
    /// Why the hold could not be placed.
    problem: Option<String>,
}

impl Form {
    pub fn new(
        subject: Subject,
        people: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let kind = Kind::Version;
        let typed = cx.new(|cx| InputState::new(window, cx).placeholder(kind.example()));
        cx.subscribe(&typed, |form, _, event, cx| {
            match event {
                InputEvent::Change => {
                    form.logins.open = true;
                    form.logins.marked = None;
                    form.problem = None;
                }
                InputEvent::PressEnter { .. } => form.place(cx),
                InputEvent::Focus | InputEvent::Blur => {}
            }
            cx.notify();
        })
        .detach();
        typed.update(cx, |typed, cx| typed.focus(window, cx));
        Self {
            subject,
            people,
            kind,
            kinds: Menu::closed(),
            kind_focus: cx.focus_handle(),
            typed,
            logins: Menu::closed(),
            placing: None,
            problem: None,
        }
    }

    fn condition(&self, cx: &Context<Self>) -> Option<Until> {
        self.kind.condition(&self.typed.read(cx).value())
    }

    fn place(&mut self, cx: &mut Context<Self>) {
        let Some(until) = self.condition(cx).filter(|_| self.placing.is_none()) else {
            return;
        };
        let Subject { repository, number } = &self.subject;
        let placed = Backend::of(cx).place_hold(repository, *number, until);
        self.problem = None;
        self.placing = Some(cx.spawn(async move |form, cx| {
            let placed = placed.await;
            form.update(cx, |form, cx| {
                form.placing = None;
                match placed {
                    Ok(held) => cx.emit(Done::Placed(held)),
                    Err(error) => form.problem = Some(error),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn show_kinds(&mut self, open: bool, cx: &mut Context<Self>) {
        self.kinds.open = open;
        self.kinds.marked = Kind::ALL.iter().position(|kind| *kind == self.kind);
        cx.notify();
    }

    fn choose_kind(&mut self, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        self.kinds.open = false;
        self.kind = kind;
        self.problem = None;
        self.logins = Menu::closed();
        self.typed.update(cx, |typed, cx| {
            typed.set_value("", window, cx);
            typed.set_placeholder(kind.example(), window, cx);
            typed.focus(window, cx);
        });
        cx.notify();
    }

    fn choose_login(&mut self, login: String, window: &mut Window, cx: &mut Context<Self>) {
        self.problem = None;
        self.logins = Menu::closed();
        self.typed.update(cx, |typed, cx| {
            typed.set_value(login, window, cx);
            typed.focus(window, cx);
        });
        cx.notify();
    }

    fn suggested(&self, cx: &Context<Self>) -> Vec<String> {
        match self.kind {
            Kind::Reply => suggested(&self.people, &self.typed.read(cx).value()),
            Kind::Version | Kind::Pull => Vec::new(),
        }
    }

    fn step_kinds(&mut self, down: bool, cx: &mut Context<Self>) {
        // While the list is closed, `Select` opens it for the same key.
        if self.kinds.open {
            self.kinds.step(down, Kind::ALL.len());
            cx.notify();
        }
    }

    fn step_logins(&mut self, down: bool, cx: &mut Context<Self>) {
        let items = self.suggested(cx).len();
        if items == 0 {
            return;
        }
        // Otherwise the text box would move its caret to the start or the end.
        cx.stop_propagation();
        self.logins.open = true;
        self.logins.step(down, items);
        cx.notify();
    }

    fn kind_control(
        &self,
        look: &Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let form = cx.entity().downgrade();
        let confirmed = form.clone();
        let ringed = self.kind_focus.is_focused(window) && window.last_input_was_keyboard();
        let control = control(ringed, look)
            .id("kind-control")
            .justify_between()
            .h(px(28.))
            .w(WIDTH)
            .rounded(px(8.))
            .pl(px(10.))
            .pr(px(8.))
            .on_click(cx.listener(|form, _, _, cx| form.show_kinds(!form.kinds.open, cx)))
            .child(self.kind.label())
            .child(icon("chevron-down", 16., look.muted_foreground));
        let items = Kind::ALL.iter().enumerate().map(|(index, &kind)| {
            item("kind", index, |form| &mut form.kinds, &self.kinds, look, cx)
                .justify_between()
                .on_click(
                    cx.listener(move |form, _, window, cx| form.choose_kind(kind, window, cx)),
                )
                .child(kind.label())
                .when(kind == self.kind, |item| {
                    item.child(icon("check", 16., look.foreground))
                })
                .into_any_element()
        });
        let items = items.collect();
        div()
            .capture_action(cx.listener(|form, _: &SelectDown, _, cx| form.step_kinds(true, cx)))
            .capture_action(cx.listener(|form, _: &SelectUp, _, cx| form.step_kinds(false, cx)))
            .child(
                Select::new("kind")
                    .accessibility_label("Hold until")
                    .accessibility_value(self.kind.label())
                    .focus_handle(&self.kind_focus)
                    .open(self.kinds.open)
                    .on_open_change(move |open, _, cx| {
                        form.update(cx, |form, cx| form.show_kinds(open, cx)).ok();
                    })
                    .on_confirm(move |window, cx| {
                        confirmed
                            .update(cx, |form, cx| {
                                let marked = form.kinds.marked.unwrap_or_default();
                                form.choose_kind(Kind::ALL[marked], window, cx);
                            })
                            .ok();
                    })
                    .child(under(
                        "kinds",
                        control,
                        items,
                        |form| &mut form.kinds,
                        &self.kinds,
                        look,
                        cx,
                    )),
            )
    }

    fn value_control(
        &self,
        look: &Look,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let logins = self.suggested(cx);
        let control = text_box(&self.typed, look, window, cx)
            .h(px(28.))
            .w(WIDTH)
            .text_size(px(12.))
            .line_height(px(16.))
            .capture_any_mouse_down(cx.listener(|form, _, _, cx| {
                form.logins.open = true;
                cx.notify();
            }));
        let items = logins.iter().enumerate().map(|(index, login)| {
            let chosen = login.clone();
            item(
                "login",
                index,
                |form| &mut form.logins,
                &self.logins,
                look,
                cx,
            )
            .font_family(MONO)
            .text_size(px(12.))
            .line_height(px(16.))
            .on_click(cx.listener(move |form, _, window, cx| {
                form.choose_login(chosen.clone(), window, cx);
            }))
            .child(avatar(Some(login), 16., look, cx))
            .child(div().min_w_0().truncate().child(login.clone()))
            .into_any_element()
        });
        let items = items.collect();
        div()
            .capture_action(cx.listener(|form, _: &MoveDown, _, cx| form.step_logins(true, cx)))
            .capture_action(cx.listener(|form, _: &MoveUp, _, cx| form.step_logins(false, cx)))
            .capture_action(cx.listener(|form, _: &Enter, window, cx| {
                let marked = form.logins.marked.filter(|_| form.logins.open);
                let login = marked.and_then(|marked| form.suggested(cx).into_iter().nth(marked));
                if let Some(login) = login {
                    // Otherwise the same key would also submit the form.
                    cx.stop_propagation();
                    form.choose_login(login, window, cx);
                }
            }))
            .capture_action(cx.listener(|form, _: &Escape, _, cx| {
                if form.logins.open {
                    cx.stop_propagation();
                    form.logins = Menu::closed();
                    cx.notify();
                }
            }))
            .child(under(
                "logins",
                control,
                items,
                |form| &mut form.logins,
                &self.logins,
                look,
                cx,
            ))
    }
}

/// One line of a menu. Callers add what it says and what a click does.
fn item(
    name: &'static str,
    index: usize,
    menu: fn(&mut Form) -> &mut Menu,
    shown: &Menu,
    look: &Look,
    cx: &Context<Form>,
) -> Stateful<gpui_kit::Div> {
    row()
        .id((name, index))
        .w_full()
        .gap(px(6.))
        .rounded(px(8.))
        .px(px(6.))
        .py(px(4.))
        .text_size(px(13.))
        .line_height(px(20.))
        .when(shown.marked == Some(index), |item| item.bg(look.accent))
        .on_mouse_move(cx.listener(move |form, _, _, cx| {
            let menu = menu(form);
            if menu.marked != Some(index) {
                menu.marked = Some(index);
                cx.notify();
            }
        }))
}

/// A control, with its menu under it while the menu is open and has items.
fn under(
    id: &'static str,
    control: impl IntoElement,
    items: Vec<AnyElement>,
    menu: fn(&mut Form) -> &mut Menu,
    shown: &Menu,
    look: &Look,
    cx: &Context<Form>,
) -> Popup {
    let bounds = shown.control.clone();
    let popup = Popup::new(id, control)
        .offset(px(4.))
        .on_position(move |_, control| bounds.set(control));
    if !shown.open || items.is_empty() {
        return popup;
    }
    let black = gpui_kit::black().opacity(0.1);
    let edge = look.foreground.opacity(0.1);
    popup.content(
        div()
            .id((id, 0_usize))
            .w(WIDTH)
            .max_h(px(240.))
            .overflow_y_scroll()
            .track_scroll(&shown.scroll)
            .rounded(px(10.))
            .bg(look.sidebar)
            .p(px(4.))
            .text_color(look.foreground)
            .shadow(vec![
                box_shadow(px(0.), px(0.), px(0.), px(1.), edge),
                box_shadow(px(0.), px(4.), px(6.), px(-1.), black),
                box_shadow(px(0.), px(2.), px(4.), px(-2.), black),
            ])
            .on_mouse_down_out(
                cx.listener(move |form, event: &gpui_kit::MouseDownEvent, _, cx| {
                    let menu = menu(form);
                    // The control handles a press on itself. Closing the menu here too would make
                    // the kind control's click open it again.
                    if !menu.control.get().contains(&event.position) {
                        menu.open = false;
                        cx.notify();
                    }
                }),
            )
            .children(items),
    )
}

impl Render for Form {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = *cx.global::<Look>();
        let ready = self.placing.is_none() && self.condition(cx).is_some();
        row()
            .flex_wrap()
            .gap(px(8.))
            .text_size(px(13.))
            .line_height(px(20.))
            .child("Hold until")
            .child(self.kind_control(&look, window, cx))
            .child(self.value_control(&look, window, cx))
            .child(
                filled_button("place", ready, &look)
                    .when(ready, |button| {
                        button.on_click(cx.listener(|form, _, _, cx| form.place(cx)))
                    })
                    .child("Hold"),
            )
            .child(
                button("cancel", &look)
                    .h(px(28.))
                    .px(px(10.))
                    .text_size(px(12.8))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Done::Cancelled)))
                    .child("Cancel"),
            )
            .children(self.problem.as_ref().map(|problem| failure(problem, &look)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_condition_is_read_with_or_without_its_sign() {
        let version = |version: &str| Until::Version {
            version: version.to_owned(),
        };
        let reply = |login: &str| Until::Reply {
            login: login.to_owned(),
        };
        for (kind, typed, expected) in [
            (Kind::Version, " v0.6.0 ", Some(version("v0.6.0"))),
            (Kind::Version, "  ", None),
            (Kind::Pull, "#784", Some(Until::Pull { number: 784 })),
            (Kind::Pull, "784", Some(Until::Pull { number: 784 })),
            (Kind::Pull, "0", None),
            (Kind::Pull, "7.5", None),
            (Kind::Pull, "#", None),
            (Kind::Reply, "@ada", Some(reply("ada"))),
            (Kind::Reply, "ada", Some(reply("ada"))),
            (Kind::Reply, "@", None),
        ] {
            assert_eq!(kind.condition(typed), expected, "{kind:?} {typed:?}");
        }
    }

    #[test]
    fn a_whole_login_suggests_nobody() {
        let people = ["Ada".to_owned(), "adalbert".to_owned(), "grace".to_owned()];
        assert_eq!(suggested(&people, ""), people);
        assert_eq!(suggested(&people, "@AD"), people[..2]);
        assert!(suggested(&people, "ada").is_empty());
        assert!(suggested(&people, "linus").is_empty());
    }
}
