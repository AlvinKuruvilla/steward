//! Remembers whether the reader chose the light or the dark theme.

use std::path::{Path, PathBuf};

use gpui_kit::{App, WindowAppearance};

fn file(data: &Path) -> PathBuf {
    data.join("theme")
}

/// Whether to start in the dark theme: as last chosen, or else as macOS is.
pub fn is_dark(data: &Path, cx: &App) -> bool {
    match std::fs::read_to_string(file(data)).as_deref() {
        Ok("dark") => true,
        Ok("light") => false,
        _ => matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    }
}

pub fn save(dark: bool, data: &Path) {
    let theme = if dark { "dark" } else { "light" };
    // The theme still changes if this fails. Only the next start is affected.
    if let Err(error) = std::fs::write(file(data), theme) {
        eprintln!("could not remember the theme: {error}");
    }
}
