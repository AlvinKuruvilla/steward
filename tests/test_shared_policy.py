"""Check `policy.parse` against the rule files in `data/policy_cases.json`.

`crates/core/tests/policy.rs` reads the same cases. Each has a rule file's text and
the policies it holds, or null if the file is refused.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any

import pytest

from steward.policy import PolicyError, parse

CASES = json.loads((Path(__file__).parent / "data" / "policy_cases.json").read_text())


@pytest.mark.parametrize("case", CASES, ids=lambda case: case["case"])
def test_a_rule_file_reads_as_the_shared_case(case: dict[str, Any]) -> None:
    if case["policies"] is None:
        with pytest.raises(PolicyError):
            parse(case["text"])
        return
    assert {
        name: {
            "unrequested_open": policy.unrequested_open,
            "bots_unrequested_open": policy.bots_unrequested_open,
            "bot_logins": sorted(policy.bot_logins),
        }
        for name, policy in parse(case["text"]).items()
    } == case["policies"]
