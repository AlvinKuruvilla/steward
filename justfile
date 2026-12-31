# Steward's commands. `just` with no argument lists them.

set dotenv-load := true
set quiet := true

github_token := env("GITHUB_TOKEN", `gh auth token 2>/dev/null || echo ""`)

# Development keeps its own database. Without --data-dir the backend uses the
# installed app's directory, and `just clean` would delete that app's data.
data_dir := "tmp/data"

default:
    @just --list

# The desktop app, with hot reload. The shell starts the backend from this
# repository with its database in tmp/data.
dev:
    GITHUB_TOKEN={{github_token}} web/node_modules/.bin/tauri dev

# The API alone on port 8000, for curl. Requests need `Authorization: Bearer dev`.
serve:
    GITHUB_TOKEN={{github_token}} STEWARD_API_TOKEN=dev uv run steward serve --data-dir {{data_dir}} --port 8000

# A SQLite shell on the development database, for reading the log directly.
db:
    sqlite3 {{data_dir}}/steward.db

# Throw the development database away. Everything in it can be synced again
# except the holds. The rules in steward.toml, beside it, cannot be either, so
# that file stays.
clean:
    rm -f {{data_dir}}/steward.db {{data_dir}}/steward.db-wal {{data_dir}}/steward.db-shm

# Regenerate src/steward/github_api from queries/, against GitHub's current
# schema. Run it after changing a query, and commit both.
#
# ariadne-codegen depends on ruff, so in the dev group it would hold back the
# ruff that formats this project. It runs through uvx instead.
graphql:
    mkdir -p tmp
    curl --fail --silent --show-error --location --max-time 120 https://docs.github.com/public/fpt/schema.docs.graphql --output tmp/github.graphql
    rm -rf src/steward/github_api
    uvx ariadne-codegen@0.19.0

# Each test makes its own database file, so this never touches tmp/data.
test *args:
    uv run pytest {{args}}

check:
    uv run ruff format --check src tests
    uv run ruff check src tests
    uv run mypy --strict src/steward
    uv run mypy tests
    uv run pytest -q
    cd web && pnpm exec tsc --noEmit -p tsconfig.app.json
    cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test
    cd src-tauri && cargo fmt --check && cargo clippy --all-targets -- -D warnings

fix:
    uv run ruff format src tests
    uv run ruff check --fix src tests
    cargo fmt
    cd src-tauri && cargo fmt
