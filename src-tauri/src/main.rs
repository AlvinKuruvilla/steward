//! The desktop app: a window around the interface, and the commands it calls.
//!
//! Each command opens the database or asks GitHub, and answers in JSON. The
//! interface's side of them is `web/src/api.ts`.
//!
//! A debug build keeps its database in the repository's `tmp/data`, so development
//! never touches an installed copy's data.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::BTreeMap;
use std::fmt::Display;
use std::path::PathBuf;

use steward::github::{Conversation, GitHub};
use steward::rules;
use steward::sync::Syncs;
use steward::views::{self, Held, PullRequest, Repository, Standing, Until, Which};
use steward_store::Store;
use tauri::{Manager, State};

/// What every command shares.
struct App {
    /// Holds `steward.db` and `steward.toml`.
    data_dir: PathBuf,
    /// The connection to GitHub, or why there is none.
    github: Result<GitHub, String>,
    syncs: Syncs,
}

impl App {
    fn database(&self) -> PathBuf {
        self.data_dir.join("steward.db")
    }

    /// Opened for each command, so that no connection is shared between threads.
    fn store(&self) -> Result<Store, String> {
        Store::open(&self.database()).map_err(shown)
    }

    fn github(&self) -> Result<&GitHub, String> {
        self.github.as_ref().map_err(Clone::clone)
    }
}

/// An error as the interface shows it.
fn shown(error: impl Display) -> String {
    error.to_string()
}

// A command without `async` runs on the main thread, where a slow read would freeze the
// window.

#[tauri::command(async)]
fn repositories(app: State<'_, App>) -> Result<Vec<Repository>, String> {
    views::repositories(&app.store()?, app.syncs.all()).map_err(shown)
}

/// Starts reading a repository's history, and returns before it is read.
#[tauri::command]
async fn add_repository(
    app: State<'_, App>,
    owner: String,
    name: String,
) -> Result<Repository, String> {
    let github = app.github()?.clone();
    let progress = app.syncs.start(github, app.database(), &owner, &name);
    Ok(progress.into())
}

#[tauri::command(async)]
fn queue(app: State<'_, App>, owner: &str, name: &str) -> Result<Vec<Standing>, String> {
    // Read for each command, so that an edit to the file applies at once.
    let rules = rules::load(&app.data_dir, owner, name).map_err(shown)?;
    views::queue(&app.store()?, &rules, owner, name, Which::Open).map_err(shown)
}

#[tauri::command(async)]
fn pull_request(
    app: State<'_, App>,
    owner: &str,
    name: &str,
    number: u64,
) -> Result<PullRequest, String> {
    let rules = rules::load(&app.data_dir, owner, name).map_err(shown)?;
    views::pull_request(&app.store()?, &rules, owner, name, number).map_err(shown)
}

#[tauri::command(async)]
fn place_hold(
    app: State<'_, App>,
    owner: &str,
    name: &str,
    number: u64,
    until: Until,
) -> Result<Held, String> {
    views::place_hold(&app.store()?, owner, name, number, &until).map_err(shown)
}

#[tauri::command(async)]
fn clear_hold(app: State<'_, App>, owner: &str, name: &str, number: u64) -> Result<(), String> {
    views::clear_hold(&app.store()?, owner, name, number).map_err(shown)
}

#[tauri::command]
async fn conversation(
    app: State<'_, App>,
    owner: String,
    name: String,
    number: u64,
) -> Result<Conversation, String> {
    let github = app.github()?.for_a_screen();
    github
        .conversation(&owner, &name, number)
        .await
        .map_err(shown)
}

/// The URL of an account's picture, or `None` if there is no such account.
#[tauri::command]
async fn avatar(app: State<'_, App>, login: String) -> Result<Option<String>, String> {
    let github = app.github()?.for_a_screen();
    github.avatar(&login).await.map_err(shown)
}

#[tauri::command]
async fn label_colours(
    app: State<'_, App>,
    owner: String,
    name: String,
) -> Result<BTreeMap<String, String>, String> {
    let github = app.github()?.for_a_screen();
    github.label_colours(&owner, &name).await.map_err(shown)
}

/// Connects with the token in `GITHUB_TOKEN`.
///
/// TODO(alvin): an installed app is not started from a shell, so it needs another way to
/// get a token.
async fn connect() -> Result<GitHub, String> {
    let token = std::env::var("GITHUB_TOKEN").unwrap_or_default();
    if token.is_empty() {
        return Err("GITHUB_TOKEN is not set".to_owned());
    }
    GitHub::new(token).map_err(shown)
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .setup(|app| {
            let data_dir = if cfg!(debug_assertions) {
                PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../tmp/data")
            } else {
                app.path().app_data_dir()?
            };
            let state = App {
                data_dir,
                github: tauri::async_runtime::block_on(connect()),
                syncs: Syncs::default(),
            };
            // Created before the first commands, because two that create it at the same
            // time can fail. Each command that reads the database opens it again and
            // would show the same error, so this one is only printed.
            if let Err(error) = state.store() {
                eprintln!("{error}");
            }
            app.manage(state);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            repositories,
            add_repository,
            queue,
            pull_request,
            place_hold,
            clear_hold,
            conversation,
            avatar,
            label_colours,
        ])
        .run(tauri::generate_context!())
        .expect("tauri.conf.json and the bundled interface are valid");
}
