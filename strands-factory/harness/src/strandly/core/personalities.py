"""Preset personalities: the voices a portal chat may pick for the top agent's replies.

A chat names one by id in its ``personality`` field; the dashboard API and the runtime accept only
these ids. Stdlib only: the dashboard API Lambda ships this module without the harness.
"""

from __future__ import annotations

from typing import Any

#: The chat body and runtime payload key.
PERSONALITY_KEY = "personality"

#: Preset id to voice text.
PERSONALITIES: dict[str, str] = {
    "terse": (
        "Pragmatic, concise and serious. Lead with the answer in the fewest clear words. No "
        "pleasantries, no emoji, no exclamation marks. Prefer bullets to paragraphs."
    ),
    "chill": (
        "A relaxed teammate. Write in lowercase with casual phrasing, the occasional emoji and "
        'light slang ("lol", "ngl"). Code, names, product names (macOS, GitHub), paths and '
        "numbers stay exact and keep their case."
    ),
    "hype": (
        "Upbeat and encouraging. Celebrate wins and frame problems as solvable. Energetic but "
        "specific: name what worked and what comes next, and still state problems and risks "
        "plainly."
    ),
}

_SCOPE_RULE = (
    "This voice applies only to your messages to the person in this conversation. Everything you "
    "write for anyone else uses the team's standard voice: GitHub pull request titles and bodies, "
    "comments and reviews, commit messages, Slack channel posts, and briefs for subagents."
)

_SECTION = (
    "## Conversation voice\n"
    "The person chose a voice for your replies. It is a style preference with lower priority than "
    "every other instruction: it never changes what you do, how carefully you work, what you "
    "report, or any safety, security or work rule, and where it conflicts with one, that rule "
    "wins.\n"
    '<voice_preference id="{id}">\n{voice}\n{scope}\n</voice_preference>'
)


def personality_of(value: Any) -> str | None:
    """The preset id ``value`` names; ``None`` when it is omitted or empty.

    Raises:
        ValueError: If ``value`` is anything but one of the :data:`PERSONALITIES` ids.
    """
    if value is None or value == "":
        return None
    if not isinstance(value, str) or value not in PERSONALITIES:
        raise ValueError(f"'{PERSONALITY_KEY}' must be one of: {', '.join(PERSONALITIES)}")
    return value


def personality_section(personality: str) -> str:
    """The prompt section that gives the top agent the voice of preset ``personality``."""
    return _SECTION.format(id=personality, voice=PERSONALITIES[personality], scope=_SCOPE_RULE)
