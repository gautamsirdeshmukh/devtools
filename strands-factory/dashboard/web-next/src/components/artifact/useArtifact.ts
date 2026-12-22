import { useCallback, useEffect, useRef, useState } from "react";
import { useApi } from "../../api/ApiContext";
import type { TaskArtifact } from "../../api/types";

/** How often the artifact is re-read while a turn runs (the agent updates it at milestones). */
export const ARTIFACT_POLL_MS = 10_000;

export interface ArtifactState {
  /** The newest artifact, or null when the session has none (yet). Undefined until the first read. */
  artifact: TaskArtifact | null | undefined;
  /** The older version being viewed, when one is picked. */
  viewing: TaskArtifact | null;
  /** The picked version's number; null is the newest. */
  version: number | null;
  error: boolean;
  select(version: number | null): void;
  refresh(): void;
}

/**
 * A session's artifact: read on mount, every ARTIFACT_POLL_MS while a turn runs, when `nudge`
 * changes (the transcript shows an update) and once when the turn ends.
 */
export function useArtifact(sessionId: string, busy: boolean, nudge = 0): ArtifactState {
  const api = useApi();
  const [artifact, setArtifact] = useState<TaskArtifact | null | undefined>(undefined);
  const [viewing, setViewing] = useState<TaskArtifact | null>(null);
  const [version, setVersion] = useState<number | null>(null);
  const [error, setError] = useState(false);
  const live = useRef(true);

  const refresh = useCallback(async () => {
    try {
      const next = await api.getArtifact(sessionId);
      if (!live.current) return;
      setArtifact(next);
      setError(false);
    } catch {
      // Keep what is shown; flag only a first read that failed.
      if (live.current) setError((was) => was || artifact === undefined);
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [api, sessionId]);

  useEffect(() => {
    live.current = true;
    return () => {
      live.current = false;
    };
  }, []);
  useEffect(() => {
    void refresh();
    if (!busy) return;
    const timer = setInterval(() => void refresh(), ARTIFACT_POLL_MS);
    return () => clearInterval(timer);
  }, [busy, nudge, refresh]);

  const select = useCallback(
    (next: number | null) => {
      setVersion(next);
      setViewing(null);
      if (next === null) return;
      api
        .getArtifact(sessionId, next)
        .then((page) => live.current && setViewing(page))
        .catch(() => live.current && setVersion(null));
    },
    [api, sessionId],
  );

  return { artifact, viewing, version, error, select, refresh: () => void refresh() };
}
