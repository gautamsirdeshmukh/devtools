"""Strands Desktop's app-link sign-in redirect is on the portal's Cognito client only when a
deployment opts in (``desktop_callback``); by default no custom-scheme redirect exists."""
from __future__ import annotations

import sys
from pathlib import Path

import aws_cdk as cdk
import pytest
from aws_cdk.assertions import Template

if sys.version_info < (3, 11):
    pytest.skip("the CDK app reads uv.lock with tomllib", allow_module_level=True)

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "infra"))
from stacks.common import Naming  # noqa: E402
from stacks.dashboard_stack import DESKTOP_CALLBACK, DashboardStack  # noqa: E402

_ENV = cdk.Environment(account="111111111111", region="us-west-2")


def _callbacks(**kwargs: bool) -> list[object]:
    stack = DashboardStack(cdk.App(), "Dashboard", naming=Naming(name="example-agent", env="dev"), env=_ENV, **kwargs)
    ((_, client),) = Template.from_stack(stack).find_resources("AWS::Cognito::UserPoolClient").items()
    return client["Properties"]["CallbackURLs"]


def test_no_desktop_redirect_by_default():
    assert not any(isinstance(u, str) and u.startswith("strands-desktop:") for u in _callbacks())


def test_a_deployment_can_add_the_desktop_redirect():
    assert DESKTOP_CALLBACK in _callbacks(desktop_callback=True)
