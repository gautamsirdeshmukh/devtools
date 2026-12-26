"""Print the public API breakages from a base commit to the checked-out code, as JSON.

Usage: griffe_breakages.py PACKAGE SEARCH_PATH BASE_COMMIT REPO_ROOT
"""

import json
import re
import sys
from pathlib import Path

import griffe

ANSI = re.compile(r"\x1b\[[0-9;]*m")


def main() -> None:
    package, search, base, repo = sys.argv[1:5]
    old = griffe.load_git(package, ref=base, repo=repo, search_paths=[search])
    new = griffe.load(package, search_paths=[str(Path(repo) / search)])
    breakages = [
        {
            "path": b.obj.path,
            "kind": b.kind.value,
            "explanation": ANSI.sub("", b.explain(style=griffe.ExplanationStyle.ONE_LINE)),
            "file": str(b.obj.relative_filepath),
            "line": b.obj.lineno,
        }
        for b in griffe.find_breaking_changes(old, new)
    ]
    print(json.dumps(breakages))


main()
