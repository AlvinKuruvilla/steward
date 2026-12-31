# Steward's commands. `just` with no argument lists them.

set dotenv-load := true
set quiet := true

github_token := env("GITHUB_TOKEN", `gh auth token 2>/dev/null || echo ""`)

# Where a debug build keeps its database. `src-tauri/src/main.rs` names it too.
data_dir := "tmp/data"

default:
    @just --list

# The desktop app, with hot reload.
dev:
    GITHUB_TOKEN={{github_token}} web/node_modules/.bin/tauri dev

# The GPUI trial. It opens on the inbox, or on the pull request in
# `just window precogly/precogly#107`. `--dark` and `--light` choose the theme.
window *args:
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
    cd web && pnpm exec tsc --noEmit -p tsconfig.app.json
    cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
    cd src-tauri && cargo fmt --check && cargo clippy --all-targets -- -D warnings
    cd window && cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test

fix:
    cargo fmt
    cd src-tauri && cargo fmt
    cd window && cargo fmt
