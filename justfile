# Steward's commands. `just` with no argument lists them.

set dotenv-load := true
set quiet := true

github_token := env("GITHUB_TOKEN", `gh auth token 2>/dev/null || echo ""`)

# Where the app keeps its database. `window/src/main.rs` names it too.
data_dir := "tmp/data"

default:
    @just --list

# `just dev precogly/precogly#107` opens that pull request in place of the inbox.
# `--dark` and `--light` choose the theme for one run.
#
# Run the app
dev *args:
    GITHUB_TOKEN={{github_token}} cargo run --manifest-path window/Cargo.toml -- {{args}}

# A SQLite shell on the development database, for reading the log directly.
db:
    sqlite3 {{data_dir}}/steward.db

# Throw the development database away. Everything in it can be synced again
# except the holds. The rules in steward.toml, beside it, cannot be either, so
# that file stays.
clean:
    rm -f {{data_dir}}/steward.db {{data_dir}}/steward.db-wal {{data_dir}}/steward.db-shm

# Each test makes its own database file, so this never touches tmp/data.
test *args:
    cargo test {{args}}

check:
    cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
    cd window && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test

fix:
    cargo fmt
    cd window && cargo fmt
