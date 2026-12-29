"""Tests for `steward.toml`: settings read, `PolicyError` messages, `Policy.is_bot`."""

from __future__ import annotations

from pathlib import Path

import pytest

from steward.model import ActorType
from steward.policy import FILENAME, Holds, Policy, PolicyError, load, parse

RULES = """
["precogly/precogly".review]
unrequested_open = "reviewer"

["precogly/precogly".bots]
unrequested_open = "nobody"
logins = ["K8s-Triage-Robot"]
"""


def test_every_setting_is_read() -> None:
    assert parse(RULES) == {
        "precogly/precogly": Policy(
            unrequested_open=Holds.REVIEWER,
            bots_unrequested_open=Holds.NOBODY,
            bot_logins=frozenset({"k8s-triage-robot"}),
        )
    }


def test_a_setting_left_out_is_no_rule() -> None:
    rules = parse('["precogly/precogly".review]\nunrequested_open = "nobody"')
    assert rules["precogly/precogly"].bots_unrequested_open is Holds.UNKNOWN


@pytest.mark.parametrize(
    ("text", "message"),
    [
        ("[review", "not valid TOML"),
        ('[review]\nunrequested_open = "reviewer"', "'review' is not a repository"),
        ("[precogly.precogly.review]", "'precogly' is not a repository"),
        ('"a/b" = 1', "a/b must be a table"),
        ('["a/b".reviews]', "a/b has no setting 'reviews'"),
        ('["a/b".review]\nunrequested = "x"', "a/b.review has no setting"),
        ('["a/b".review]\nunrequested_open = "me"', "must be one of 'reviewer'"),
        ('["a/b".review]\nunrequested_open = ["reviewer"]', "must be one of"),
        ('["a/b".bots]\nlogins = "x"', "a/b.bots.logins must be a list"),
        ('["a/b".bots]\n["A/b".bots]', "'A/b' appears twice"),
    ],
)
def test_a_mistake_names_what_to_change(text: str, message: str) -> None:
    with pytest.raises(PolicyError) as caught:
        parse(text)
    assert message in str(caught.value)


def test_a_repository_is_found_whatever_its_case(tmp_path: Path) -> None:
    (tmp_path / FILENAME).write_text(RULES)
    assert load(tmp_path, "Precogly", "precogly").unrequested_open is Holds.REVIEWER


def test_no_file_and_no_entry_are_both_no_rules(tmp_path: Path) -> None:
    assert load(tmp_path, "precogly", "precogly") == Policy()
    (tmp_path / FILENAME).write_text(RULES)
    assert load(tmp_path, "tokio-rs", "tokio") == Policy()


def test_an_error_names_the_file(tmp_path: Path) -> None:
    (tmp_path / FILENAME).write_text("[review")
    with pytest.raises(PolicyError, match=FILENAME):
        load(tmp_path, "precogly", "precogly")


def test_a_bot_is_known_by_type_or_by_name() -> None:
    rules = Policy(bot_logins=frozenset({"k8s-triage-robot"}))
    assert rules.is_bot("dependabot[bot]", ActorType.BOT)
    assert rules.is_bot("K8s-triage-robot", ActorType.USER)
    assert not rules.is_bot("ada", ActorType.USER)
    assert not rules.is_bot(None, None)
