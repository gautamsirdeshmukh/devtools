"""Every CDK app a test creates synthesizes into a directory that is removed when it's done.

``cdk.App()`` without an ``outdir`` writes a ``cdk.out*`` directory, with a copy of every asset,
into the system temp dir, and nothing removes it: tens of gigabytes over many runs. Here an app
without one synthesizes into a pytest temp directory of its own (not ``tmp_path``, which a test
may bundle as an asset). It is removed after the test that made it, or for an app a module-scoped
fixture made, after the module.
"""

from __future__ import annotations

import shutil
import tempfile
from collections.abc import Iterator
from typing import Any

import aws_cdk
import pytest

_made: list[str] = []


def _remove_since(start: int) -> None:
    for outdir in _made[start:]:
        shutil.rmtree(outdir, ignore_errors=True)
    del _made[start:]


@pytest.fixture(autouse=True, scope="session")
def _cdk_outdirs(tmp_path_factory: pytest.TempPathFactory) -> Iterator[None]:
    app = aws_cdk.App
    base = tmp_path_factory.getbasetemp()

    def scoped(*args: Any, **kwargs: Any) -> aws_cdk.App:
        if not args and kwargs.get("outdir") is None:
            _made.append(tempfile.mkdtemp(prefix="cdk.out-", dir=base))
            kwargs["outdir"] = _made[-1]
        return app(*args, **kwargs)

    with pytest.MonkeyPatch.context() as patch:
        patch.setattr(aws_cdk, "App", scoped)
        yield
    _remove_since(0)


@pytest.fixture(autouse=True, scope="module")
def _cdk_module_outdirs(_cdk_outdirs: None) -> Iterator[None]:
    start = len(_made)
    yield
    _remove_since(start)


@pytest.fixture(autouse=True)
def _cdk_test_outdirs(_cdk_outdirs: None) -> Iterator[None]:
    start = len(_made)
    yield
    _remove_since(start)
