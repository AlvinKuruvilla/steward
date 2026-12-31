//! A trial of GPUI: one pull request's conversation, drawn to match the web interface.
//!
//! ```text
//! steward-window [--dark] precogly/precogly#107
//! ```
//!
//! It reads the development database in `tmp/data` and asks GitHub for the conversation,
//! with the token in `GITHUB_TOKEN`. Opening the database applies any pending migrations.
//! The trial makes no other write to it, and writes nothing to GitHub.

mod events;
mod images;
mod look;
mod page;
mod parts;

use std::path::Path;
use std::sync::Arc;

use anyhow::Context as _;
use gpui_kit::prelude::*;
use gpui_kit::{App, Bounds, TitlebarOptions, WindowBounds, WindowOptions, px, size};
use steward::github::GitHub;
use steward::{rules, views};
use steward_store::Store;

use crate::images::Images;
use crate::look::Look;
use crate::page::{Page, Subject};

fn main() -> anyhow::Result<()> {
    let mut dark = false;
    let mut subject = None;
    for argument in std::env::args().skip(1) {
        match argument.as_str() {
            "--dark" => dark = true,
            _ => subject = Some(Subject::parse(&argument)?),
        }
    }
    let subject = subject.context("name a pull request, such as precogly/precogly#107")?;

    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("../tmp/data");
    let store = Store::open(&data.join("steward.db")).context("open the database")?;
    let Subject {
        owner,
        name,
        number,
    } = &subject;
    let rules = rules::load(&data, owner, name).context("read steward.toml")?;
    let pull = views::pull_request(&store, &rules, owner, name, *number)
        .context("read the pull request")?;

    // octocrab and reqwest need Tokio. GPUI runs an executor of its own.
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .context("start Tokio")?;
    let token = std::env::var("GITHUB_TOKEN").context("read GITHUB_TOKEN")?;
    let github = {
        let _inside = runtime.enter();
        GitHub::new(token)
            .context("connect to GitHub")?
            .for_a_screen()
    };

    let handle = runtime.handle().clone();
    gpui_kit::application()
        // `Assets` has only the icons the kit itself uses. An icon missing from the set
        // is drawn as nothing, without an error.
        .with_assets(gpui_kit::assets::AllAssets)
        .with_http_client(Arc::new(Images::new(handle.clone())))
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            Look::install(dark, cx);
            cx.on_window_closed(|cx, _| cx.quit()).detach();

            // The web window is 1280 by 820. The trial draws neither its sidebar, 224
            // wide, nor its header, 52 tall, so it opens at 1056 by 768.
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1056.), px(768.)),
                    cx,
                ))),
                titlebar: Some(TitlebarOptions {
                    title: Some("Steward".into()),
                    ..Default::default()
                }),
                ..Default::default()
            };
            gpui_kit::open_window(options, cx, move |_, cx| {
                cx.new(|cx| Page::new(subject, pull, github, &handle, cx))
            })
            .detach_and_log_err(cx);
        });
    Ok(())
}
