"""Check that pipelines skills and agent definitions match the protocol.

Every skill names a real `RoleInput` variant and an emitted schema that the protocol says the
variant outputs. Every agent definition is well-formed and names an existing skill.

    python check_skills.py [--agents DIR ...] [--fresh]

The repo's `agents/` examples are always checked; `--agents` adds more definition directories.
`--fresh` also re-emits the schemas from the protocol crate (needs cargo) and fails on drift.
Exits 1 and prints one line per problem when anything is wrong.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
import tempfile
from pathlib import Path

if sys.version_info >= (3, 11):
    import tomllib
else:
    import tomli as tomllib

PIPELINES = Path(__file__).resolve().parent.parent

# Variants no agent runs: the sandbox executes the gates itself.
NON_AGENT_ROLES = {"gates"}
# A skill whose role writes no JSON: its commit is the whole output.
COMMIT_OUTPUT = "commit"
COMMIT_MARKER = "Output: none beyond the commit"

HARNESSES = {"claude", "codex", "strands"}
ACCOUNTS = {"shared", "byoa"}
EFFORTS = {"low", "medium", "high", "xhigh", "max"}
TOOLS = {"read", "shell", "edit", "ask", "search_memory", "web"}
# The arbiter runs on the definition of the role that raised the disputed item.
INHERITS_RUNTIME = {"arbiter"}


def parse_frontmatter(text: str) -> dict[str, str]:
    """Parse the `key: value` and folded `key: >` lines between the leading `---` fences."""
    lines = text.splitlines()
    if not lines or lines[0] != "---":
        return {}
    try:
        end = lines.index("---", 1)
    except ValueError:
        return {}
    fields: dict[str, str] = {}
    key = None
    for line in lines[1:end]:
        if key and line.startswith("  "):
            fields[key] = (fields[key] + " " + line.strip()).strip()
            continue
        name, sep, value = line.partition(":")
        if not sep:
            continue
        key = name.strip()
        value = value.strip()
        fields[key] = "" if value == ">" else value
    return fields


def focuses(meta: dict[str, str]) -> list[str]:
    """The comma-separated `focus` values of a skill, such as a critic's."""
    return [focus.strip() for focus in meta.get("focus", "").split(",") if focus.strip()]


def load_protocol(schemas: Path) -> tuple[dict[str, str], set[str], dict[str, str]]:
    """Return RoleInput role tag -> description, the lens values, and schema file -> title."""
    role_input = json.loads((schemas / "role-input.schema.json").read_text())
    variants = {
        shape["properties"]["role"]["const"]: " ".join(shape.get("description", "").split())
        for shape in role_input["oneOf"]
    }
    lenses = {shape["const"] for shape in role_input["$defs"]["Lens"]["oneOf"]}
    titles = {
        path.name: json.loads(path.read_text()).get("title", "")
        for path in schemas.glob("*.schema.json")
    }
    return variants, lenses, titles


def check_skills(skills: Path, schemas: Path) -> tuple[list[str], dict[str, dict[str, str]]]:
    """Check every skill against the protocol; return the problems and the parsed skills."""
    variants, lenses, titles = load_protocol(schemas)
    problems: list[str] = []
    found: dict[str, dict[str, str]] = {}
    lens_skills: dict[str, str] = {}
    names = {path.name for path in skills.iterdir() if path.is_dir()}

    for skill_md in sorted(skills.glob("*/SKILL.md")):
        name = skill_md.parent.name
        text = skill_md.read_text()
        meta = parse_frontmatter(text)
        found[name] = meta
        where = f"skills/{name}"
        for field in ("name", "description", "input", "output"):
            if not meta.get(field):
                problems.append(f"{where}: frontmatter lacks `{field}`")
        if meta.get("name") and meta["name"] != name:
            problems.append(f"{where}: name `{meta['name']}` differs from its directory")

        role, output = meta.get("input", ""), meta.get("output", "")
        description = variants.get(role)
        if role and description is None:
            problems.append(f"{where}: `{role}` is not a RoleInput variant")
        elif description is not None:
            if f"`{role}` variant of `RoleInput`" not in text:
                problems.append(f"{where}: body never states the `{role}` variant of `RoleInput`")
            if output == COMMIT_OUTPUT:
                if COMMIT_MARKER not in description:
                    problems.append(f"{where}: the `{role}` variant outputs JSON, not a commit")
            elif output:
                title = titles.get(output)
                if title is None:
                    problems.append(f"{where}: schema `{output}` is not in schemas/")
                elif f"Output: [`{title}`]" not in description:
                    problems.append(f"{where}: the `{role}` variant does not output `{title}`")
                elif f"`{output}`" not in text.split("---", 2)[-1]:
                    problems.append(f"{where}: body never names `{output}`")

        if role == "lens":
            lens = meta.get("lens", "")
            if lens not in lenses:
                problems.append(f"{where}: `lens: {lens}` is not a Lens ({sorted(lenses)})")
            elif lens in lens_skills:
                problems.append(f"{where}: lens `{lens}` is also {lens_skills[lens]}")
            else:
                lens_skills[lens] = name

        for focus in focuses(meta):
            if f"## Focus: {focus}" not in text:
                problems.append(f"{where}: focus `{focus}` has no `## Focus: {focus}` section")

        for ref in re.findall(r"`([\w./-]+\.md)`", text):
            if ref.startswith("references/"):
                target = skill_md.parent / ref
            elif ref.split("/", 1)[0] in names:
                target = skills / ref
            else:
                continue
            if not target.is_file():
                problems.append(f"{where}: references missing file `{ref}`")

    covered = {meta.get("input") for meta in found.values()}
    for role in sorted(set(variants) - NON_AGENT_ROLES - covered):
        problems.append(f"RoleInput variant `{role}` has no skill")
    for lens in sorted(lenses - set(lens_skills)):
        problems.append(f"lens `{lens}` has no skill")
    return problems, found


def check_agents(directory: Path, skills: dict[str, dict[str, str]]) -> list[str]:
    """Check every agent definition in a directory."""
    if not directory.is_dir():
        return [f"{directory}: not a directory"]
    problems: list[str] = []
    models: dict[str, set[str]] = {}
    for path in sorted(directory.glob("*.toml")):
        where = f"{directory.name}/{path.name}"
        try:
            agent = tomllib.loads(path.read_text())
        except tomllib.TOMLDecodeError as error:
            problems.append(f"{where}: {error}")
            continue
        role, skill = agent.get("role", ""), agent.get("skill", "")
        if skill not in skills:
            problems.append(f"{where}: skill `{skill}` does not exist")
        else:
            allowed = {f"{skill}-{focus}" for focus in focuses(skills[skill])} or {skill}
            if role not in allowed:
                problems.append(f"{where}: role `{role}` must be one of {sorted(allowed)}")

        if role in INHERITS_RUNTIME:
            if "harness" in agent or "chain" in agent:
                problems.append(f"{where}: `{role}` runs on the raising role's harness and chain")
        else:
            if agent.get("harness") not in HARNESSES:
                problems.append(f"{where}: harness must be one of {sorted(HARNESSES)}")
            chain = agent.get("chain")
            if not isinstance(chain, list) or not chain:
                problems.append(f"{where}: chain must be a non-empty array of hops")
                chain = []
            for i, hop in enumerate(chain):
                if not isinstance(hop, dict) or not isinstance(hop.get("model"), str):
                    problems.append(f"{where}: chain[{i}] needs a `model` string")
                    continue
                if hop.get("account") not in ACCOUNTS:
                    problems.append(
                        f"{where}: chain[{i}].account must be one of {sorted(ACCOUNTS)}"
                    )
                if hop.get("effort") not in EFFORTS:
                    problems.append(f"{where}: chain[{i}].effort must be one of {sorted(EFFORTS)}")
            models[role] = {
                hop["model"] for hop in chain if isinstance(hop, dict) and "model" in hop
            }

        tools = agent.get("tools")
        if not isinstance(tools, list) or not set(tools) <= TOOLS:
            problems.append(f"{where}: tools must be a list drawn from {sorted(TOOLS)}")
        timeout, heartbeat = agent.get("timeout_secs"), agent.get("heartbeat_secs")
        if not (
            isinstance(timeout, int) and isinstance(heartbeat, int) and 0 < heartbeat < timeout
        ):
            problems.append(f"{where}: need 0 < heartbeat_secs < timeout_secs")

    shared = models.get("port-validator", set()) & models.get("implementer", set())
    if shared:
        problems.append(
            f"{directory.name}: port-validator shares models with implementer: {shared}"
        )
    return problems


def check_fresh(schemas: Path) -> list[str]:
    """Re-emit the schemas from the protocol crate and report any that differ from `schemas`."""
    with tempfile.TemporaryDirectory() as out:
        subprocess.run(
            ["cargo", "run", "-q", "-p", "pipelines-protocol", "--bin", "emit-schemas", out],
            cwd=PIPELINES,
            check=True,
        )
        emitted = {path.name: path.read_text() for path in Path(out).iterdir()}
    committed = {path.name: path.read_text() for path in schemas.glob("*.schema.json")}
    return [
        f"schemas/{name}: stale, re-run emit-schemas"
        for name in sorted(emitted.keys() | committed.keys())
        if emitted.get(name) != committed.get(name)
    ]


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--agents", type=Path, action="append", default=[])
    parser.add_argument("--fresh", action="store_true", help="also re-emit and compare schemas")
    args = parser.parse_args(argv)
    problems = check_fresh(PIPELINES / "schemas") if args.fresh else []
    found, skills = check_skills(PIPELINES / "skills", PIPELINES / "schemas")
    problems += found
    for directory in [PIPELINES / "agents", *args.agents]:
        problems += check_agents(directory, skills)
    for problem in problems:
        print(problem)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
