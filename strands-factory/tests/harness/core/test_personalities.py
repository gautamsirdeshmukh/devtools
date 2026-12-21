"""Preset personalities: the accepted ids, the prompt section, and who gets the voice."""

from __future__ import annotations

import pytest
from strands.multiagent import AgentSpec
from strands.sandbox.not_a_sandbox_local_environment import NotASandboxLocalEnvironment

from model_seam import use_model
from strandly.core.agent import assemble_agent
from strandly.core.config import Config
from strandly.core.context import RuntimeContext
from strandly.core.personalities import PERSONALITIES, personality_of, personality_section
from strandly.core.prompt.compose import compose
from strandly.serve.cache import agent_cache_key
from strandly.tools.subagent import make_builder

_SECTION = "## Conversation voice"
_SCOPE = "This voice applies only to your messages to the person in this conversation."


def test_the_presets_are_terse_chill_and_hype():
    assert list(PERSONALITIES) == ["terse", "chill", "hype"]


@pytest.mark.parametrize("value", ["terse", "chill", "hype"])
def test_a_preset_id_is_accepted(value):
    assert personality_of(value) == value


@pytest.mark.parametrize("value", [None, ""])
def test_an_omitted_or_empty_personality_is_the_standard_voice(value):
    assert personality_of(value) is None


@pytest.mark.parametrize(
    "value", ["Terse", "pirate", "strandly", " chill", "x" * 10_000, 1, True, ["hype"], {"id": "hype"}]
)
def test_anything_else_is_refused_without_echoing_it(value):
    with pytest.raises(ValueError) as refused:
        personality_of(value)
    assert str(refused.value) == "'personality' must be one of: terse, chill, hype"


@pytest.mark.parametrize("personality", list(PERSONALITIES))
def test_the_section_is_a_delimited_lower_priority_preference_with_the_public_output_rule(personality):
    section = personality_section(personality)
    assert section.startswith(_SECTION + "\n")
    assert "lower priority than every other instruction" in section
    assert "never changes what you do" in section
    body = section.split(f'<voice_preference id="{personality}">\n', 1)[1]
    voice, rest = body.split("\n", 1)
    assert voice == PERSONALITIES[personality]
    assert rest.endswith("\n</voice_preference>")
    assert _SCOPE in rest
    for public in ("GitHub pull request titles and bodies", "comments and reviews", "commit messages",
                   "Slack channel posts", "briefs for subagents"):
        assert public in rest


def test_the_voices_say_what_they_promise():
    assert "no emoji, no exclamation marks" in PERSONALITIES["terse"]
    assert "lowercase" in PERSONALITIES["chill"] and "keep their case" in PERSONALITIES["chill"]
    assert "Celebrate wins" in PERSONALITIES["hype"] and "risks" in PERSONALITIES["hype"]


def test_compose_adds_the_voice_after_the_person_and_nothing_without_one():
    plain = compose(person="Octo Cat")
    assert _SECTION not in plain and "voice_preference" not in plain
    voiced = compose(person="Octo Cat", personality="chill")
    assert voiced.startswith(plain)
    assert voiced.endswith(personality_section("chill"))


def test_a_subagent_role_stays_last():
    out = compose("You are a strict reviewer.", personality="hype")
    assert out.index(_SECTION) < out.index("strict reviewer")


def test_only_the_top_agent_gets_the_voice(monkeypatch, tmp_path, text_model):
    use_model(monkeypatch, lambda _model: text_model("ok"))
    config = Config(values={})
    ctx = RuntimeContext(cwd=str(tmp_path), personality="terse")

    def prompt(context: RuntimeContext, depth: int = 0) -> str:
        return str(assemble_agent(config, context, spawn_depth=depth).system_prompt)

    assert prompt(ctx).count(personality_section("terse")) == 1
    assert _SECTION not in prompt(RuntimeContext(cwd=str(tmp_path)))
    assert _SECTION not in prompt(ctx, depth=1)
    child = make_builder(config, ctx, NotASandboxLocalEnvironment())(AgentSpec())
    assert _SECTION not in str(child.system_prompt)


def test_each_personality_gets_its_own_cached_agent():
    def key(personality: str | None) -> str | None:
        return agent_cache_key(RuntimeContext(session_id="portal-s1", personality=personality))

    assert key(None) == "portal-s1"
    assert key("chill") == "portal-s1#voice-chill"
    assert len({key(None), key("terse"), key("chill"), key("hype")}) == 4
    chosen = RuntimeContext(session_id="portal-s1", model="openai/gpt-5", effort="low", personality="hype")
    assert agent_cache_key(chosen) == "portal-s1#model-openai/gpt-5@low#voice-hype"
