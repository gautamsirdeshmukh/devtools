"""Every CDK app a test creates synthesizes into that test's own temp directory.

``cdk.App()`` without an ``outdir`` writes a ``cdk.out*`` directory into the system temp dir that
nothing removes, gigabytes over many runs. Here an app without one gets the test's ``tmp_path``,
which pytest cleans up.
"""

from __future__ import annotations

import itertools
from pathlib import Path
from typing import Any

import aws_cdk
import pytest


@pytest.fixture(autouse=True)
def _cdk_outdir(monkeypatch: pytest.MonkeyPatch, tmp_path: Path) -> None:
    app = aws_cdk.App
    count = itertools.count()

    def scoped(*args: Any, **kwargs: Any) -> aws_cdk.App:
        if not args and kwargs.get("outdir") is None:
            kwargs["outdir"] = str(tmp_path / f"cdk.out.{next(count)}")
        return app(*args, **kwargs)

    monkeypatch.setattr(aws_cdk, "App", scoped)
