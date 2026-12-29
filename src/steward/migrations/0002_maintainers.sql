-- Who can push to each repository, as of its last sync.
--
-- A snapshot, not part of the log: a sync reads who has access now, and
-- `events` records no access changes, so replaying it cannot rebuild these rows.

CREATE TABLE maintainers (
    repo_id INTEGER NOT NULL REFERENCES repositories(id),
    login   TEXT    NOT NULL,
    PRIMARY KEY (repo_id, login)
) STRICT;

-- NULL when there is no list: no sync has read one, or the last sync's account
-- could not push (GitHub shows the list only to accounts that can). NULL is a
-- different answer from an empty list.
ALTER TABLE repositories ADD COLUMN maintainers_read_at TEXT
    CHECK (maintainers_read_at IS strftime('%Y-%m-%dT%H:%M:%SZ', maintainers_read_at));
