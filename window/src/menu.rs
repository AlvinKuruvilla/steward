//! The menu bar, and the shortcuts for its items.

use gpui_kit::base::input::{Copy, Cut, Paste, SelectAll};
use gpui_kit::{App, KeyBinding, Menu, MenuItem, OsAction, Window, actions};

actions!(steward, [Close, Hide, Minimize, Quit]);

pub fn init(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &Close, cx| in_front(cx, Window::remove_window));
    cx.on_action(|_: &Minimize, cx| in_front(cx, |window| window.minimize_window()));
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-w", Close, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);
    cx.set_menus([
        Menu::new("Steward").items([
            MenuItem::action("Hide Steward", Hide),
            MenuItem::separator(),
            MenuItem::action("Quit Steward", Quit),
        ]),
        // The text boxes bind the keys for these.
        Menu::new("Edit").items([
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Close", Close),
        ]),
    ]);
}

/// Changes the window in front, if there is one.
fn in_front(cx: &mut App, change: impl FnOnce(&mut Window) + 'static) {
    // Deferred, because a shortcut runs while its window is being updated, and a window
    // cannot be updated inside its own update.
    cx.defer(|cx| {
        if let Some(window) = cx.active_window() {
            window.update(cx, |_, window, _| change(window)).ok();
        }
    });
}
