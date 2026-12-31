//! Reads a repository's rules from `steward.toml`.

use std::io;
use std::path::{Path, PathBuf};

use steward_core::policy::{Policy, PolicyError, parse};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("cannot read {path}: {source}")]
    Unreadable { path: PathBuf, source: io::Error },
    #[error("{path}: {source}")]
    Invalid { path: PathBuf, source: PolicyError },
}

/// The rules for one repository, or [`Policy::default`] if none were written.
///
/// `directory` is where `steward.toml` is, beside the database.
///
/// # Errors
///
/// If the file exists and cannot be read, or is not a rule file.
pub fn load(directory: &Path, owner: &str, name: &str) -> Result<Policy, Error> {
    let path = directory.join("steward.toml");
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Policy::default()),
        Err(source) => return Err(Error::Unreadable { path, source }),
    };
    let mut policies = parse(&text).map_err(|source| Error::Invalid { path, source })?;
    let repository = format!("{owner}/{name}").to_lowercase();
    Ok(policies.remove(&repository).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use steward_core::policy::Holder;

    use super::*;

    #[test]
    fn rules_are_found_in_any_case_and_a_broken_file_is_named() {
        let directory = tempfile::tempdir().expect("a directory");
        let load = || load(directory.path(), "Ada", "Engine");
        assert_eq!(load().expect("no file"), Policy::default());

        let path = directory.path().join("steward.toml");
        let rule = "[\"ada/engine\".review]\nunrequested_open = \"reviewer\"\n";
        std::fs::write(&path, rule).expect("a write");
        assert_eq!(load().expect("rules").unrequested_open, Holder::Reviewer);

        std::fs::write(&path, "[").expect("a write");
        let error = load().expect_err("not TOML").to_string();
        assert!(
            error.starts_with(&format!("{}: ", path.display())),
            "{error}"
        );
    }
}
