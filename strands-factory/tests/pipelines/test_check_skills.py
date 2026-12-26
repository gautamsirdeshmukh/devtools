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
    assert {meta["input"] for meta in found.values()} == set(
        variants
    ) - check_skills.NON_AGENT_ROLES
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
            "implementer",
            "output: implementation.schema.json",
            "output: fix.schema.json",
            ["skills/implementer: the `implementer` variant does not output `FixReport`"],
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
harness = "{harness}"
skill = "{skill}"
tools = ["read", "shell"]
timeout_secs = {timeout}
heartbeat_secs = 300

[[chain]]
model = "{model}"
account = "shared"
effort = "{effort}"
"""

_ALTERNATE = """
[alternate]
harness = "{harness}"

[[alternate.chain]]
model = "other-family"
account = "shared"
effort = "{effort}"
"""


def _write(directory: Path, role: str, **fields: object) -> None:
    values = {
        "role": role,
        "skill": check_skills.roles(_skills()).get(role, role),
        "harness": "claude",
        "timeout": 3600,
        "model": "model-a",
        "effort": "xhigh",
        **fields,
    }
    text = _AGENT.format(**values)
    if alternate := values.get("alternate"):
        text += _ALTERNATE.format(**alternate)
    (directory / f"{values.pop('file', role)}.toml").write_text(text)


def _skills() -> dict[str, dict[str, str]]:
    return check_skills.check_skills(PIPELINES / "skills", PIPELINES / "schemas")[1]


def _agents(
    tmp_path: Path, *, complete: bool = False, **definitions: dict[str, object]
) -> list[str]:
    for role, fields in definitions.items():
        _write(tmp_path, role.replace("_", "-"), **fields)
    return check_skills.check_agents(tmp_path, _skills(), complete=complete)


def test_the_roles_come_from_the_skills() -> None:
    assert check_skills.roles(_skills()) == {
        "planner": "planner",
        "plan-critic-correctness": "plan-critic",
        "plan-critic-buildability": "plan-critic",
        "test-writer": "test-writer",
        "implementer": "implementer",
        "fixer": "fixer",
        "lens-reviewer": "lens-reviewer",
        "lens-api-bar-raiser": "lens-api-bar-raiser",
        "lens-adversarial-tester": "lens-adversarial-tester",
        "verifier": "verifier",
        "port-validator": "port-validator",
        "review-drafter": "review-drafter",
    }


def test_valid_agent_definitions_pass(tmp_path: Path) -> None:
    assert (
        _agents(
            tmp_path,
            plan_critic_correctness={},
            planner={"alternate": {"harness": "codex", "effort": "high"}},
            implementer={"harness": "codex", "effort": "minimal"},
            port_validator={"model": "model-b"},
        )
        == []
    )


def test_agent_definition_problems_are_reported(tmp_path: Path) -> None:
    _write(tmp_path, "planner", skill="plannr")
    _write(tmp_path, "plan-critic-style", skill="plan-critic")
    _write(tmp_path, "fixer", timeout=300)
    _write(tmp_path, "verifier", file="verify")
    _write(tmp_path, "lens-reviewer", harness="codex", effort="max")
    _write(tmp_path, "test-writer", alternate={"harness": "claude", "effort": "xhigh"})
    _write(tmp_path, "implementer")
    _write(tmp_path, "port-validator")
    problems = check_skills.check_agents(tmp_path, _skills())
    name = tmp_path.name
    assert problems == [
        f"{name}/fixer.toml: need 0 < heartbeat_secs < timeout_secs",
        f"{name}/lens-reviewer.toml: chain[0].effort must be one of"
        " ['high', 'low', 'medium', 'minimal', 'xhigh'] for codex",
        f"{name}/plan-critic-style.toml: role `plan-critic-style` is not a pipelines role"
        f" ({sorted(check_skills.roles(_skills()))})",
        f"{name}/planner.toml: role `planner` runs skill `planner`, not `plannr`",
        f"{name}/test-writer.toml: alternate must be the other model family's harness",
        f"{name}/verify.toml: role `verifier` must match the file name",
        f"{name}: port-validator shares models with implementer: {{'model-a'}}",
    ]


def test_a_deployment_defines_every_role(tmp_path: Path) -> None:
    problems = _agents(tmp_path, complete=True, planner={})
    assert problems == [
        f"{tmp_path.name}: no definition for role `{role}`"
        for role in sorted(set(check_skills.roles(_skills())) - {"planner"})
    ]


def test_the_arbiter_has_no_definition(tmp_path: Path) -> None:
    assert _agents(tmp_path, arbiter={"skill": "arbiter"}) == [
        f"{tmp_path.name}/arbiter.toml: the arbiter has no definition:"
        " it runs on the raising role's definition"
    ]
