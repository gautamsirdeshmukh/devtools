/**
 * The Overview's data: your conversations and schedules from the dashboard API, review requests,
 * failing checks and mentions from GitHub (browser token), and the dismiss and acted memory in
 * localStorage. Refreshes while the page is visible and publishes the open Needs-you count.
 */
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useApi, useDataSource } from "../../api/ApiContext";
import { MOCK_PORTAL_ACTOR } from "../../api/fixtures";
import type { InvocationContext, Schedule, SessionSummary } from "../../api/types";
import { useUser } from "../../auth/auth";
import { useAuth } from "../../auth/AuthContext";
import { useGitHub } from "../../github/GitHubContext";
import { loadModelSelection, selectionForTurn } from "../../lib/modelChoice";
import { getPersonLogin, subscribePersonLogin } from "../../lib/person";
import { getScope, subscribeScope } from "../../lib/scope";
import { getUserContext } from "../../lib/userContext";
import { setNeedsCount } from "../../shell/needsCount";
import { apiErrorMessage } from "../schedules/schedule";
import {
  actedEntry,
  buildActivity,
  buildNeeds,
  launchOutcome,
  parseActed,
  parseDismissed,
  portalActor,
  pruneActed,
  pruneDismissed,
  visibleNeeds,
  type Activity,
  type ActedMap,
  type DismissedMap,
  type NeedAction,
  type NeedItem,
} from "./data";
import { OVERVIEW_QUERY, overviewVariables, parseOverview, type OverviewGitHubFacts, type OverviewResponse } from "./github";

const DISMISSED_KEY = "strandly.overview.dismissed";
const ACTED_KEY = "strandly.overview.acted";
const API_POLL_MS = 30_000;
export const GITHUB_POLL_MS = 2 * 60_000;
/** A launched run shows in the session list a moment later. */
const AFTER_ACTION_MS = 1_500;

export const BUSY_NOTICE = "Strandly is busy with this one. Try again in a minute.";

interface Load<T> {
  data: T | null;
  error: string | null;
}

export type GitHubState =
  | { status: "loading" }
  | { status: "ready"; facts: OverviewGitHubFacts }
  | { status: "no-token" }
  | { status: "error"; error: string };

function readStored(key: string): unknown {
  try {
    return JSON.parse(localStorage.getItem(key) ?? "null");
  } catch {
    return null;
  }
}

function writeStored(key: string, value: unknown): void {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // storage unavailable: the choice holds for this page only
  }
}

export const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

/** Re-run `fn` every `ms` while the tab is visible, and once when it becomes visible again. */
export function useVisiblePoll(fn: () => void, ms: number): void {
  const latest = useRef(fn);
  useEffect(() => {
    latest.current = fn;
  });
  useEffect(() => {
    const tick = () => {
      if (document.visibilityState === "visible") latest.current();
    };
    const timer = window.setInterval(tick, ms);
    document.addEventListener("visibilitychange", tick);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [ms]);
}

export interface OverviewModel {
  login: string;
  now: number;
  /** Conversations loaded (Needs you and the lists can render). */
  ready: boolean;
  sessionsError: string | null;
  schedulesError: string | null;
  github: GitHubState;
  needs: NeedItem[];
  activity: Activity;
  /** Launches in flight, by event id. */
  pending: ReadonlySet<string>;
  /** A card's inline message (busy, or a failed launch), by event id. */
  notices: Readonly<Record<string, string>>;
  act: (item: NeedItem, action: NeedAction) => Promise<void>;
  dismiss: (item: NeedItem) => void;
  retry: () => void;
}

export function useOverview(): OverviewModel {
  const api = useApi();
  const dataSource = useDataSource();
  const { identity } = useAuth();
  const { client, viewer, validating, tokenError } = useGitHub();
  const user = useUser();
  const personLogin = useSyncExternalStore(subscribePersonLogin, getPersonLogin, getPersonLogin);
  const scope = useSyncExternalStore(subscribeScope, getScope, getScope);
  const login = viewer?.login || user.login || personLogin;
  // The mock deployment has no Cognito sign-in; its viewer is the mock API's portal subject.
  const scheduleActor = portalActor(identity) ?? (dataSource === "mock" ? MOCK_PORTAL_ACTOR.actor : null);

  const [now, setNow] = useState(() => Date.now());
  const [sessions, setSessions] = useState<Load<SessionSummary[]>>({ data: null, error: null });
  const [schedules, setSchedules] = useState<Load<Schedule[]>>({ data: null, error: null });
  const [github, setGithub] = useState<GitHubState>({ status: "loading" });
  const [dismissed, setDismissed] = useState<DismissedMap>(() => pruneDismissed(parseDismissed(readStored(DISMISSED_KEY)), Date.now()));
  const [acted, setActed] = useState<ActedMap>(() => pruneActed(parseActed(readStored(ACTED_KEY)), Date.now()));
  const [pending, setPending] = useState<ReadonlySet<string>>(new Set());
  const [notices, setNotices] = useState<Record<string, string>>({});

  const loadSessions = useCallback(() => {
    api
      .listSessions()
      .then((data) => setSessions({ data, error: null }))
      .catch((e) => setSessions((s) => ({ data: s.data, error: message(e) })));
  }, [api]);

  const loadSchedules = useCallback(() => {
    api
      .listSchedules()
      .then((list) => setSchedules({ data: list.jobs, error: null }))
      .catch((e) => setSchedules((s) => ({ data: s.data, error: apiErrorMessage(e) })));
  }, [api]);

  const githubLogin = viewer?.login ?? null;
  const reqId = useRef(0);
  const loadGithub = useCallback(
    (fresh: boolean) => {
      if (!client || !githubLogin) return;
      const id = ++reqId.current;
      client
        .graphql<OverviewResponse>(OVERVIEW_QUERY, overviewVariables(githubLogin, scope.orgs, Date.now()), { fresh })
        .then((res) => id === reqId.current && setGithub({ status: "ready", facts: parseOverview(res, githubLogin) }))
        .catch((e) => id === reqId.current && setGithub((g) => (g.status === "ready" && fresh ? g : { status: "error", error: message(e) })));
    },
    [client, githubLogin, scope.orgs],
  );

  useEffect(() => {
    loadSessions();
    loadSchedules();
  }, [loadSessions, loadSchedules]);

  useEffect(() => {
    if (!client) setGithub({ status: "no-token" });
    else if (tokenError) setGithub({ status: "error", error: tokenError });
    else if (validating || !githubLogin) setGithub({ status: "loading" });
    else {
      setGithub({ status: "loading" });
      loadGithub(false);
    }
  }, [client, tokenError, validating, githubLogin, loadGithub]);

  useVisiblePoll(() => {
    setNow(Date.now());
    loadSessions();
    loadSchedules();
  }, API_POLL_MS);
  useVisiblePoll(() => loadGithub(true), GITHUB_POLL_MS);

  const facts = github.status === "ready" ? github.facts : null;
  const all = useMemo(
    () =>
      buildNeeds({
        login,
        sessions: sessions.data ?? [],
        schedules: schedules.data ?? [],
        scheduleActor,
        github: facts,
        now,
      }),
    [login, sessions.data, schedules.data, scheduleActor, facts, now],
  );

  // State-based clearing needs every source settled; until then only expiry applies.
  const settled = sessions.data !== null && schedules.data !== null && (github.status === "ready" || github.status === "no-token");
  const liveActed = useMemo(
    () => (settled ? pruneActed(acted, now, all, sessions.data ?? []) : pruneActed(acted, now)),
    [settled, acted, now, all, sessions.data],
  );
  // liveActed is a subset of acted, so equal sizes mean nothing cleared.
  useEffect(() => {
    if (Object.keys(liveActed).length === Object.keys(acted).length) return;
    setActed(liveActed);
    writeStored(ACTED_KEY, liveActed);
  }, [liveActed, acted]);

  const needs = useMemo(() => visibleNeeds(all, dismissed, liveActed), [all, dismissed, liveActed]);
  const activity = useMemo(
    () => buildActivity({ login, sessions: sessions.data ?? [], all, visible: needs, acted: liveActed, github: facts, now }),
    [login, sessions.data, all, needs, liveActed, facts, now],
  );

  const githubPending = github.status === "loading";
  useEffect(() => {
    // The badge keeps the last known count while you're on other pages.
    if (sessions.data !== null && !githubPending) setNeedsCount(needs.length);
  }, [sessions.data, githubPending, needs.length]);

  const notify = (id: string, text: string | null) =>
    setNotices((n) => {
      const next = { ...n };
      if (text) next[id] = text;
      else delete next[id];
      return next;
    });

  const remember = (id: string, entry: ActedMap[string]) =>
    setActed((a) => {
      const next = { ...a, [id]: entry };
      writeStored(ACTED_KEY, next);
      return next;
    });

  const act = async (item: NeedItem, action: NeedAction) => {
    if (action.type !== "ask" && action.type !== "run") return;
    setPending((p) => new Set(p).add(item.id));
    notify(item.id, null);
    try {
      if (action.type === "ask") {
        const context: InvocationContext = { surface: "maintainer-portal", view: "overview", ...(item.viewing ? { viewing: item.viewing } : {}) };
        if (user.login) context.user = { login: user.login, name: user.name };
        const userContext = getUserContext();
        if (userContext) context.userContext = userContext;
        const launch = await api.startChat(item.sessionId, action.message, {
          noInterrupt: true,
          triggerSource: "portal:chat",
          invocationContext: context,
          ...selectionForTurn(loadModelSelection()),
        });
        if (launchOutcome("chat", launch.status) === "busy") notify(item.id, BUSY_NOTICE);
        else remember(item.id, actedEntry(item, action, Date.now()));
      } else {
        const out = await api.runSchedule(action.scheduleId);
        const outcome = launchOutcome("schedule", out.status);
        if (outcome === "busy") notify(item.id, BUSY_NOTICE);
        else if (outcome === "failed") notify(item.id, out.detail ? `The run didn't start: ${out.detail}` : "The run didn't start. Try again.");
        else remember(item.id, actedEntry(item, action, Date.now(), out.session_id || item.sessionId));
      }
      window.setTimeout(() => {
        loadSessions();
        loadSchedules();
      }, AFTER_ACTION_MS);
    } catch (e) {
      notify(item.id, `Couldn't reach Strandly: ${apiErrorMessage(e)}`);
    } finally {
      setPending((p) => {
        const next = new Set(p);
        next.delete(item.id);
        return next;
      });
    }
  };

  const dismiss = (item: NeedItem) =>
    setDismissed((d) => {
      const next = pruneDismissed({ ...d, [item.id]: Date.now() }, Date.now());
      writeStored(DISMISSED_KEY, next);
      return next;
    });

  const retry = () => {
    loadSessions();
    loadSchedules();
    if (github.status === "error") {
      setGithub({ status: "loading" });
      loadGithub(true);
    }
  };

  return {
    login,
    now,
    ready: sessions.data !== null,
    sessionsError: sessions.error,
    schedulesError: schedules.error,
    github,
    needs,
    activity,
    pending,
    notices,
    act,
    dismiss,
    retry,
  };
}
