"""Stall alerts: a run that makes no progress for two hours wakes the agent in its origin.

No progress means no job completed (or was reused), no unit started or ended, and no decision,
while nothing waits on the owner; :func:`explain.explain` decides it. The alert is a ``stalled``
notice carrying the explain summary, which delivery hands to the Slack head like any milestone.
A run is alerted at most once per :data:`REPEAT`: the claim on the run item is written before the
notice, so a retried check never alerts twice.
"""

from __future__ import annotations

import json
import logging
from datetime import datetime, timedelta
from typing import Any

from strandly.ops.pipelines.explain import TERMINAL, Explainer

logger = logging.getLogger(__name__)

#: At most one stall alert per run this often.
REPEAT = timedelta(hours=6)
#: Runs checked, newest first: every run still going is among them.
RECENT = 50
#: Stall notices are numbered from here, clear of the orchestrator's own notices (its event seq).
SEQ_BASE = 1_000_000_000
NOTICE = "stalled"


def _iso(at: datetime) -> str:
    return at.strftime("%Y-%m-%dT%H:%M:%SZ")


def check(store: Any, explainer: Explainer, now: datetime) -> list[str]:
    """Alert every stalled run that wasn't alerted in the last :data:`REPEAT`; the runs alerted."""
    runs, _ = store.list_runs(RECENT, None)
    alerted = []
    for run in runs:
        if run.get("status") in TERMINAL or not run.get("invoked"):
            continue
        try:
            facts = explainer.explain(run)
        except Exception:  # noqa: BLE001 — one unreadable run never stops the others' checks
            logger.exception("pipelines: could not explain run %s", run.get("run_id"))
            continue
        if not facts["stalled"]:
            continue
        run_id = run["run_id"]
        if not store.claim_stall_alert(run_id, _iso(now), _iso(now - REPEAT)):
            continue
        seq = SEQ_BASE + int(now.timestamp()) // 60 % SEQ_BASE
        store.put_notice(
            run_id,
            seq,
            NOTICE,
            {
                "summary": facts["summary"][:1500],
                "phase": facts["phase"],
                "last_progress": facts["last_progress"],
            },
        )
        alerted.append(run_id)
    print(json.dumps({"stall_check": {"checked": len(runs), "alerted": alerted}}))  # noqa: T201 — the decision log
    return alerted
