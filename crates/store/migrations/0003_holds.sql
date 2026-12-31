-- Pull requests a maintainer has set aside until a version is tagged, another
-- pull request is merged or closed, or a named person replies.
--
-- Whether a hold has lifted is worked out on each read and not stored.
--
-- `holds` is the only table a sync cannot rebuild: GitHub has no record of it.

CREATE TABLE holds (
    repo_id        INTEGER NOT NULL REFERENCES repositories(id),
    subject_number INTEGER NOT NULL,

    -- The first tag of the same package at or above this version lifts the hold.
    -- `until_package` is the tag's prefix, `tokio-util` in `tokio-util-0.7.20`,
    -- and NULL for a tag without one.
    until_package  TEXT CHECK (until_package IS NULL OR until_major IS NOT NULL),
    until_major    INTEGER CHECK (until_major >= 0),
    until_minor    INTEGER CHECK (until_minor >= 0),
    until_patch    INTEGER CHECK (until_patch >= 0),

    until_pull     INTEGER CHECK (until_pull <> subject_number),

    -- A login. A comment, review or reaction from it at or after `placed_at`
    -- lifts the hold.
    until_reply_from TEXT CHECK (until_reply_from <> ''),

    placed_at      TEXT NOT NULL DEFAULT (strftime('%Y-%m-%dT%H:%M:%SZ', 'now'))
        CHECK (placed_at IS strftime('%Y-%m-%dT%H:%M:%SZ', placed_at)),

    PRIMARY KEY (repo_id, subject_number),
    CHECK ((until_major IS NULL) = (until_minor IS NULL)
       AND (until_major IS NULL) = (until_patch IS NULL)),
    -- Exactly one condition.
    CHECK ((until_major IS NOT NULL)
         + (until_pull IS NOT NULL)
         + (until_reply_from IS NOT NULL) = 1)
) STRICT;

-- Every dated tag in the repository, as of its last sync. Names are stored as
-- GitHub sends them, including those that are not versions.
--
-- Tags and not GitHub releases: a project can tag a version without publishing a
-- release for it, as tokio does for tokio-util.
CREATE TABLE tags (
    repo_id  INTEGER NOT NULL REFERENCES repositories(id),
    name     TEXT    NOT NULL,
    -- The tagger's date for an annotated tag, the commit's for a lightweight one.
    -- Neither is when the tag was pushed.
    dated_at TEXT    NOT NULL
        CHECK (dated_at IS strftime('%Y-%m-%dT%H:%M:%SZ', dated_at)),
    PRIMARY KEY (repo_id, name)
) STRICT;

-- Reactions on the pull requests held for a reply, as of the last sync.
--
-- Not in `events`, because a reaction can be removed and `events` never deletes
-- a row.
CREATE TABLE reactions (
    node_id        TEXT    NOT NULL PRIMARY KEY,
    repo_id        INTEGER NOT NULL REFERENCES repositories(id),
    subject_number INTEGER NOT NULL,
    login          TEXT    NOT NULL,
    -- GitHub's name for it, such as `THUMBS_UP`.
    content        TEXT    NOT NULL,
    reacted_at     TEXT    NOT NULL
        CHECK (reacted_at IS strftime('%Y-%m-%dT%H:%M:%SZ', reacted_at))
) STRICT;

CREATE INDEX reactions_subject_idx ON reactions (repo_id, subject_number);
