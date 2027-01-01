//! Steward's desktop app.
//!
//! ```text
//! steward-window [--dark | --light] [--data <directory>] [precogly/precogly#107]
//! ```
//!
//! It opens on the inbox, or on the pull request named. A theme given here is used once and
//! not remembered. The database and `steward.toml` are read from `tmp/data` in the
//! repository, unless `--data` names another directory.

mod answers;
mod backend;
mod events;
mod holds;
mod images;
mod inbox;
mod look;
mod page;
mod parts;
mod shell;
mod theme;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use steward_store::Store;

use crate::answers::Answers;
use crate::backend::Backend;
use crate::images::Images;
use crate::look::Look;
use crate::page::Subject;
use crate::shell::Shell;

struct Arguments {
    dark: Option<bool>,
    /// The directory that holds `steward.db` and `steward.toml`.
    ///
    /// TODO(alvin): an installed app has no repository beside it, so it needs another default.
    data: PathBuf,
    subject: Option<Subject>,
}

fn arguments() -> anyhow::Result<Arguments> {
    let mut read = Arguments {
        dark: None,
        data: Path::new(env!("CARGO_MANIFEST_DIR")).join("../tmp/data"),
        subject: None,
    };
    let mut given = std::env::args().skip(1);
    while let Some(argument) = given.next() {
        match argument.as_str() {
            "--dark" => read.dark = Some(true),
            "--light" => read.dark = Some(false),
            "--data" => {
                let directory = given.next().context("name a directory after --data")?;
                read.data = directory.into();
            }
            _ => {
                let subject = Subject::parse(&argument);
                read.subject = Some(subject.with_context(|| {
                    format!("read {argument:?} as a pull request, such as precogly/precogly#107")
                })?);
            }
        }
    }
    Ok(read)
}

fn main() -> anyhow::Result<()> {
    let Arguments {
        dark,
        data,
        subject,
    } = arguments()?;
    // Created before the first questions, because two that create it at the same time can
    // fail.
    Store::open(&data.join("steward.db")).context("open the database")?;

    // octocrab and reqwest need Tokio. GPUI runs an executor of its own.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("start Tokio")?;
    let handle = runtime.handle().clone();

    gpui_kit::application()
        // `Assets` has only the icons the kit itself uses. An icon missing from the set
        // is drawn as nothing, without an error.
        .with_assets(gpui_kit::assets::AllAssets)
        .with_http_client(Arc::new(Images::new(handle.clone())))
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            Look::load_fonts(cx);
            Look::apply(dark.unwrap_or_else(|| theme::is_dark(&data, cx)), cx);
            cx.set_global(Backend::new(data, handle));
            Answers::install(cx);
            inbox::init(cx);
            shell::init(cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();

            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(820.)),
                    cx,
                ))),
                window_min_size: Some(size(px(720.), px(480.))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Steward".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |window, cx| {
                cx.new(|cx| Shell::new(subject, window, cx))
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}
