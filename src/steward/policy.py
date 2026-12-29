"""Rules that answer what a pull request's events cannot.

An open, non-draft pull request with no review request, approval or request for
changes has no holder in its events, so `state.py` gives it
`UNTRIAGED / UNKNOWN / UNKNOWN`. A rule file supplies the missing answer. Every
state one produces is marked `POLICY`, so a rule never passes for evidence.

The file is `steward.toml`, in the directory that holds `steward.db`:

```toml
["precogly/precogly".review]
unrequested_open = "reviewer"

["precogly/precogly".bots]
unrequested_open = "nobody"
logins = ["k8s-triage-robot"]
```

# Trade-offs

The rules live on the machine that runs Steward and not in the watched
repository, so they work for a repository its user cannot commit to. Two
maintainers of one repository each keep their own copy.

One file holds every repository's rules. That costs a nesting level in the file
and a lookup by `owner/name` in `load`. A file per repository instead needs a
directory convention and a way to spell `owner/name` as a filename.

`Holds` separates "no rule was written" from "a rule says nobody". The first
renders as unknown with no evidence and the second as a decision the maintainer
made.
"""

from __future__ import annotations

import tomllib
from dataclasses import dataclass
from enum import StrEnum
from pathlib import Path

from steward.model import ActorType

FILENAME = "steward.toml"


class PolicyError(Exception):
    """A rule file that cannot be applied, and what to change."""


class Holds(StrEnum):
    """Who a rule says is holding a pull request nobody was asked to review."""

    # The repository's reviewers. `state.py` sets `BlockedOn.REVIEWER` and names
    # no one: an `Interval` has nowhere to put a person.
    REVIEWER = "reviewer"

    # Nobody, as an answer rather than the absence of one. A dependabot bump
    # waits on a maintainer's batch decision rather than on a review.
    NOBODY = "nobody"

    # No rule was written. `UNKNOWN` stands and the interface says why.
    UNKNOWN = "unknown"


@dataclass(frozen=True, slots=True)
class Policy:
    """One repository's rules.

    Every field defaults to `UNKNOWN` or empty, so folding with `Policy()` gives
    the answer the events support alone.
    """

    # `[review] unrequested_open`
    unrequested_open: Holds = Holds.UNKNOWN

    # `[bots] unrequested_open`, for pull requests whose author is a bot.
    # Separate from the review rule because applying that rule to a dependabot
    # pull request would say a person owes dependabot a review.
    bots_unrequested_open: Holds = Holds.UNKNOWN

    # `[bots] logins`, in lower case, in addition to every account GitHub types
    # as `Bot`. This list is for the ones GitHub types as `User`, such as
    # kubernetes' `k8s-triage-robot`.
    bot_logins: frozenset[str] = frozenset()

    def is_bot(self, login: str | None, kind: ActorType | None) -> bool:
        """Whether an account is a bot, by GitHub's type or by `[bots] logins`."""
        return kind is ActorType.BOT or (
            login is not None and login.lower() in self.bot_logins
        )


def load(directory: Path, owner: str, name: str) -> Policy:
    """The rules for one repository, or `Policy()` if none were written.

    Raises `PolicyError` naming the file, and the section or key at fault if the
    file reads and parses as TOML.
    """
    path = directory / FILENAME
    try:
        text = path.read_text(encoding="utf-8")
    except FileNotFoundError:
        return Policy()
    except (OSError, UnicodeDecodeError) as err:
        raise PolicyError(f"cannot read {path}: {err}") from err
    try:
        policies = parse(text)
    except PolicyError as err:
        raise PolicyError(f"{path}: {err}") from err
    return policies.get(f"{owner}/{name}".lower(), Policy())


def parse(text: str) -> dict[str, Policy]:
    """Every repository's rules from one file, keyed `owner/name` in lower case.

    GitHub ignores case in both halves of the name, so the file may too.

    Raises `PolicyError` for invalid TOML, or naming the section or key at
    fault. A repository absent from the file is absent from the mapping.
    """
    try:
        document = tomllib.loads(text)
    except tomllib.TOMLDecodeError as err:
        raise PolicyError(f"not valid TOML: {err}") from err

    policies: dict[str, Policy] = {}
    for repository, value in document.items():
        if repository.count("/") != 1:
            raise PolicyError(
                f"{repository!r} is not a repository. Write a section as "
                f'["owner/name".review], quotes included'
            )
        key = repository.lower()
        if key in policies:
            raise PolicyError(f"{repository!r} appears twice, differing only in case")
        policies[key] = _policy(repository, value)
    return policies


def _policy(repository: str, value: object) -> Policy:
    sections = _table(repository, value, {"review", "bots"})
    review = _table(
        f"{repository}.review", sections.get("review", {}), {"unrequested_open"}
    )
    bots = _table(
        f"{repository}.bots", sections.get("bots", {}), {"unrequested_open", "logins"}
    )
    return Policy(
        unrequested_open=_holds(f"{repository}.review", review),
        bots_unrequested_open=_holds(f"{repository}.bots", bots),
        bot_logins=_logins(f"{repository}.bots", bots),
    )


def _table(where: str, value: object, allowed: set[str]) -> dict[str, object]:
    if not isinstance(value, dict):
        raise PolicyError(f"{where} must be a table, got {value!r}")
    # A misspelled key would otherwise leave its rule silently unapplied.
    unknown = sorted(set(value) - allowed)
    if unknown:
        raise PolicyError(
            f"{where} has no setting {unknown[0]!r}. It takes "
            f"{', '.join(sorted(allowed))}"
        )
    return value


def _holds(where: str, table: dict[str, object]) -> Holds:
    value = table.get("unrequested_open", Holds.UNKNOWN.value)
    # A list rather than a set, because TOML allows an array here. Arrays parse
    # as Python lists, which are unhashable, so testing a set for one raises
    # TypeError.
    choices = [choice.value for choice in Holds]
    if value not in choices:
        raise PolicyError(
            f"{where}.unrequested_open must be one of "
            f"{', '.join(map(repr, choices))}, got {value!r}"
        )
    return Holds(str(value))


def _logins(where: str, table: dict[str, object]) -> frozenset[str]:
    value = table.get("logins", [])
    if not isinstance(value, list) or not all(isinstance(v, str) for v in value):
        raise PolicyError(f"{where}.logins must be a list of strings, got {value!r}")
    return frozenset(login.lower() for login in value)
