//! Steward's colours and type, for GPUI.
//!
//! The neutral colours are from Radix's slate scale, which gives light and dark parity and
//! alpha variants without hand-mixing. The colours of states are from GitHub's Primer,
//! because maintainers already read green as open and purple as merged. The full argument is
//! in `docs/design/0002-visual-language.md`.

use std::borrow::Cow;
use std::sync::Arc;

use gpui_kit::base::text::TextViewStyle;
use gpui_kit::base::{Theme, ThemeAppearance};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, FontFeatures, Global, Hsla, Overflow, Rgba, StyleRefinement, px, relative, rems, rgb, rgba,
};

pub const SANS: &str = "Geist";
pub const MONO: &str = "Geist Mono";

/// The colours a screen is drawn in, by role.
#[derive(Clone, Copy)]
pub struct Look {
    pub dark: bool,
    pub background: Hsla,
    pub sidebar: Hsla,
    pub foreground: Hsla,
    pub muted: Hsla,
    pub muted_foreground: Hsla,
    pub border: Hsla,
    /// The border and the fill of an outlined button, which differ from `border` and
    /// `background` in the dark theme only.
    pub button_border: Hsla,
    pub button: Hsla,
    /// The border of a text box, and the ring around it while it has the keyboard.
    pub input: Hsla,
    pub ring: Hsla,
    /// Marks the row the keyboard is on.
    pub accent: Hsla,
    pub selection: Hsla,
    pub open: Hsla,
    pub merged: Hsla,
    pub closed: Hsla,
    pub attention: Hsla,
    pub draft: Hsla,
}

impl Global for Look {}

fn solid(hex: u32) -> Hsla {
    rgb(hex).into()
}

fn translucent(hex: u32) -> Hsla {
    rgba(hex).into()
}

impl Look {
    fn light() -> Self {
        Self {
            dark: false,
            background: solid(0xfcfcfd),
            sidebar: solid(0xf9f9fb),
            foreground: solid(0x1c2024),
            muted: translucent(0x0000330f),
            muted_foreground: solid(0x60646c),
            border: solid(0xd9d9e0),
            button_border: solid(0xd9d9e0),
            button: solid(0xfcfcfd),
            input: solid(0xcdced6),
            ring: solid(0xb9bbc6),
            accent: translucent(0x00002d17),
            selection: translucent(0x0009321f),
            open: solid(0x1a7f37),
            merged: solid(0x8250df),
            closed: solid(0xd1242f),
            attention: solid(0x9a6700),
            draft: solid(0x59636e),
        }
    }

    fn dark() -> Self {
        Self {
            dark: true,
            background: solid(0x111113),
            sidebar: solid(0x18191b),
            foreground: solid(0xedeef0),
            muted: translucent(0xddeaf814),
            muted_foreground: solid(0xb0b4ba),
            border: solid(0x363a3f),
            button_border: solid(0x43484e),
            button: solid(0x43484e).opacity(0.3),
            input: solid(0x43484e),
            ring: solid(0x5a6169),
            accent: translucent(0xd3edf81d),
            selection: translucent(0xd9edfe25),
            open: solid(0x3fb950),
            merged: solid(0xab7df8),
            closed: solid(0xf85149),
            attention: solid(0xd29922),
            draft: solid(0x9198a1),
        }
    }

    /// Loads Geist.
    pub fn load_fonts(cx: &App) {
        cx.text_system()
            .add_fonts(vec![
                Cow::Borrowed(include_bytes!("../fonts/Geist-Regular.ttf")),
                Cow::Borrowed(include_bytes!("../fonts/Geist-Italic.ttf")),
                Cow::Borrowed(include_bytes!("../fonts/Geist-Medium.ttf")),
                Cow::Borrowed(include_bytes!("../fonts/Geist-SemiBold.ttf")),
                Cow::Borrowed(include_bytes!("../fonts/Geist-Bold.ttf")),
                Cow::Borrowed(include_bytes!("../fonts/Geist-BoldItalic.ttf")),
                Cow::Borrowed(include_bytes!("../fonts/GeistMono-Regular.ttf")),
            ])
            .expect("the bundled fonts are valid");
    }

    /// Sets the colours for every screen and for text people wrote.
    pub fn apply(dark: bool, cx: &mut App) {
        let look = if dark { Self::dark() } else { Self::light() };
        cx.set_global(look);

        let theme = Theme::global_mut(cx);
        theme.appearance = if dark {
            ThemeAppearance::Dark
        } else {
            ThemeAppearance::Light
        };
        theme.tokens.typography.sans = SANS.into();
        theme.tokens.typography.mono = MONO.into();
        theme.tokens.colors.background = look.background;
        theme.tokens.colors.primary = look.foreground;
        theme.tokens.colors.foreground = look.foreground;
        theme.tokens.colors.muted_foreground = look.muted_foreground;
        theme.tokens.colors.border = look.border;
        theme.tokens.colors.selection = look.selection;
        cx.refresh_windows();
    }

    /// How text people wrote is set.
    pub fn written(&self) -> TextViewStyle {
        let mut code_block = StyleRefinement::default()
            .bg(self.muted)
            .border_0()
            .rounded(px(6.))
            .px(px(14.))
            .py(px(10.5))
            .text_size(px(12.32))
            .line_height(relative(1.5))
            .whitespace_nowrap();
        code_block.overflow.x = Some(Overflow::Scroll);

        TextViewStyle::default()
            .with_dark(self.dark)
            .with_foreground(self.foreground)
            .with_muted_foreground(self.muted_foreground)
            .with_link(self.foreground)
            .with_selection(self.selection)
            .with_code_background(self.muted)
            .with_border(self.border)
            // 0.7em of 14px, in rems of 16px.
            .with_paragraph_gap(rems(0.6125))
            .with_heading(|_| StyleRefinement::default().text_size(px(14.)).pb(px(9.8)))
            .with_code_block(code_block)
            .with_inline_code_style(
                StyleRefinement::default()
                    .text_size(px(12.32))
                    // Geist Mono draws `->` as one arrow.
                    .font_features(FontFeatures(Arc::new(vec![("liga".to_owned(), 0)])))
                    .bg(self.muted)
                    .rounded(px(6.))
                    .px(px(4.3))
                    .py(px(1.85)),
            )
    }

    /// The text, fill and border of a label's chip, from the label's own colour.
    ///
    /// The formulas are Primer's.
    pub fn chip(&self, hex: &str) -> Option<(Hsla, Hsla, Hsla)> {
        let fill = rgb(u32::from_str_radix(hex, 16).ok()?);
        let Rgba { r, g, b, .. } = fill;
        let lightness = r * 0.2126 + g * 0.7152 + b * 0.0722;
        let fill = Hsla::from(fill);
        if self.dark {
            let lighter = Hsla {
                l: (fill.l + (0.6 - lightness).max(0.)).min(1.),
                ..fill
            };
            return Some((lighter, fill.opacity(0.18), lighter.opacity(0.3)));
        }
        let text = if lightness < 0.453 { 1. } else { 0. };
        let border = Hsla {
            l: (fill.l - 0.25).max(0.),
            a: ((lightness - 0.96) * 100.).clamp(0., 1.),
            ..fill
        };
        Some((gpui_kit::hsla(0., 0., text, 1.), fill, border))
    }
}
