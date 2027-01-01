//! Finds the token that Steward reads GitHub with.

use std::io::ErrorKind;
use std::process::Command;

/// Where to look for the GitHub CLI. An app started from Finder does not get the shell's
/// `PATH`, so Homebrew's directories are named here.
const CLI: [&str; 3] = ["gh", "/opt/homebrew/bin/gh", "/usr/local/bin/gh"];

/// The token in `GITHUB_TOKEN`, or else the one the GitHub CLI is signed in with.
///
/// Steward stores no token of its own, because the CLI already keeps one in the Keychain.
///
/// # Errors
///
/// If there is neither, with a message that says how to sign in. Also if the CLI cannot be
/// run or prints a token that is not UTF-8, with a message that names the CLI.
pub fn find() -> Result<String, String> {
    if let Ok(token) = std::env::var("GITHUB_TOKEN")
        && !token.is_empty()
    {
        return Ok(token);
    }
    for cli in CLI {
        let asked = Command::new(cli)
            .args(["auth", "token", "--hostname", "github.com"])
            .output();
        match asked {
            Ok(answer) if answer.status.success() => {
                return String::from_utf8(answer.stdout)
                    .map(|token| token.trim().to_owned())
                    .map_err(|_| format!("{cli} gave a token that is not text"));
            }
            Ok(_) => {
                return Err("no GitHub token: run `gh auth login`, then reopen Steward".to_owned());
            }
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(format!("could not run {cli}: {error}")),
        }
    }
    Err(
        "no GitHub token: install the GitHub CLI, run `gh auth login`, then reopen Steward"
            .to_owned(),
    )
}
