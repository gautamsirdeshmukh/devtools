"""The pipelines skill check: skills name real RoleInput variants and schemas; agents are well-formed."""

from __future__ import annotations

import importlib.util
import shutil
from pathlib import Path

import pytest

PIPELINES = Path(__file__).resolve().parents[2] / "pipelines"
_spec = importlib.util.spec_from_file_location(
    "check_skills", PIPELINES / "scripts/check_skills.py"
)
assert _spec and _spec.loader
check_skills = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check_skills)


@pytest.fixture
def skills(tmp_path: Path) -> Path:
    """A copy of the shipped skills, to break one at a time."""
    shutil.copytree(PIPELINES / "skills", tmp_path / "skills")
    return tmp_path / "skills"


def _set(skills: Path, name: str, old: str, new: str) -> None:
    path = skills / name / "SKILL.md"
    text = path.read_text()
    assert old in text
    path.write_text(text.replace(old, new, 1))


def _problems(skills: Path) -> list[str]:
    return check_skills.check_skills(skills, PIPELINES / "schemas")[0]


def test_shipped_skills_and_agent_examples_pass() -> None:
    assert check_skills.main([]) == 0


def test_every_agent_role_and_lens_has_exactly_one_skill() -> None:
    _, found = check_skills.check_skills(PIPELINES / "skills", PIPELINES / "schemas")
    variants, lenses, _ = check_skills.load_protocol(PIPELINES / "schemas")
    assert {meta["input"] for meta in found.values()} == set(variants) - {"gates"}
    assert sorted(m["lens"] for m in found.values() if m["input"] == "lens") == sorted(lenses)


@pytest.mark.parametrize(
    ("name", "old", "new", "problems"),
    [
        (
            "planner",
            "input: planner",
            "input: planer",
            [
                "skills/planner: `planer` is not a RoleInput variant",
                "RoleInput variant `planner` has no skill",
            ],
        ),
        (
            "planner",
            "output: plan.schema.json",
            "output: critique.schema.json",
            ["skills/planner: the `planner` variant does not output `Critique`"],
        ),
        (
            "verifier",
            "output: verdicts.schema.json",
            "output: verdict.schema.json",
            ["skills/verifier: schema `verdict.schema.json` is not in schemas/"],
        ),
        (
            "fixer",
            "output: fix.schema.json",
            "output: commit",
            ["skills/fixer: the `fixer` variant outputs JSON, not a commit"],
        ),
        (
            "lens-reviewer",
            "lens: reviewer",
            "lens: critic",
            [
                "skills/lens-reviewer: `lens: critic` is not a Lens"
                " (['adversarial-tester', 'api-bar-raiser', 'reviewer'])",
                "lens `reviewer` has no skill",
            ],
        ),
        (
            "arbiter",
            "the `arbiter` variant of `RoleInput`",
            "the arbiter input",
            ["skills/arbiter: body never states the `arbiter` variant of `RoleInput`"],
        ),
        (
            "plan-critic",
            "## Focus: buildability",
            "## Buildability",
            ["skills/plan-critic: focus `buildability` has no `## Focus: buildability` section"],
        ),
        (
            "planner",
            "`references/port-guidance.md`",
            "`references/porting.md`",
            ["skills/planner: references missing file `references/porting.md`"],
        ),
    ],
)
def test_a_broken_skill_is_reported(
    skills: Path, name: str, old: str, new: str, problems: list[str]
) -> None:
    _set(skills, name, old, new)
    assert _problems(skills) == problems


def test_a_missing_skill_is_reported(skills: Path) -> None:
    shutil.rmtree(skills / "lens-api-bar-raiser")
    assert _problems(skills) == ["lens `api-bar-raiser` has no skill"]

    shutil.rmtree(skills / "verifier")
    assert _problems(skills) == [
        "RoleInput variant `verifier` has no skill",
        "lens `api-bar-raiser` has no skill",
    ]


_AGENT = """
role = "{role}"
harness = "claude"
skill = "{skill}"
tools = ["read", "shell"]
timeout_secs = {timeout}
heartbeat_secs = 300

[[chain]]
model = "{model}"
account = "shared"
effort = "xhigh"
"""


def _agents(tmp_path: Path, **definitions: dict[str, object]) -> list[str]:
    for file, fields in definitions.items():
        values = {"timeout": 3600, "model": "model-a", **fields}
        (tmp_path / f"{file}.toml").write_text(_AGENT.format(**values))
    _, found = check_skills.check_skills(PIPELINES / "skills", PIPELINES / "schemas")
    return check_skills.check_agents(tmp_path, found)


def test_valid_agent_definitions_pass(tmp_path: Path) -> None:
    assert (
        _agents(
            tmp_path,
            correctness={"role": "plan-critic-correctness", "skill": "plan-critic"},
            implementer={"role": "implementer", "skill": "implementer"},
            validator={"role": "port-validator", "skill": "port-validator", "model": "model-b"},
        )
        == []
    )


def test_agent_definition_problems_are_reported(tmp_path: Path) -> None:
    problems = _agents(
        tmp_path,
        a_unknown_skill={"role": "planner", "skill": "plannr"},
        b_bad_focus={"role": "plan-critic-style", "skill": "plan-critic"},
        c_bad_limits={"role": "planner", "skill": "planner", "timeout": 300},
        implementer={"role": "implementer", "skill": "implementer"},
        validator={"role": "port-validator", "skill": "port-validator"},
    )
    name = tmp_path.name
    assert problems == [
        f"{name}/a_unknown_skill.toml: skill `plannr` does not exist",
        f"{name}/b_bad_focus.toml: role `plan-critic-style` must be one of"
        " ['plan-critic-buildability', 'plan-critic-correctness']",
        f"{name}/c_bad_limits.toml: need 0 < heartbeat_secs < timeout_secs",
        f"{name}: port-validator shares models with implementer: {{'model-a'}}",
    ]


def test_the_arbiter_must_not_carry_its_own_runtime(tmp_path: Path) -> None:
    assert _agents(tmp_path, arbiter={"role": "arbiter", "skill": "arbiter"}) == [
        f"{tmp_path.name}/arbiter.toml: `arbiter` runs on the raising role's harness and chain"
    ]
