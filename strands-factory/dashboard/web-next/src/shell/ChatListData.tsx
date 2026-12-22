/**
 * The chat list's data, loaded once for the sidebar and the Chats page: the session list, and the
 * Overview's GitHub facts (read through the GitHub client's cache, which the Overview keeps fresh)
 * for the Needs-you status lines. Refreshes on navigation and while the tab is visible.
 */
import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { useLocation } from "react-router-dom";
import { useApi } from "../api/ApiContext";
import type { SessionSummary } from "../api/types";
import { useUser } from "../auth/auth";
import {
  OVERVIEW_QUERY,
  overviewVariables,
  parseOverview,
  type OverviewGitHubFacts,
  type OverviewResponse,
} from "../features/overview/github";
import { useGitHub } from "../github/GitHubContext";
import { getScope, subscribeScope } from "../lib/scope";
import { NO_FACTS, statusFacts, type StatusFacts } from "./chatList";

const POLL_MS = 30_000;

export interface ChatListData {
  /** Every session the API returned; null until the first load. */
  sessions: SessionSummary[] | null;
  error: string | null;
  facts: StatusFacts;
  login: string;
  now: number;
  reload: () => void;
}

const EMPTY: ChatListData = {
  sessions: null,
  error: null,
  facts: NO_FACTS,
  login: "",
  now: 0,
  reload: () => {},
};

const ChatListContext = createContext<ChatListData>(EMPTY);

export function useChatList(): ChatListData {
  return useContext(ChatListContext);
}

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function ChatListProvider({ children }: { children: ReactNode }) {
  const api = useApi();
  const { pathname } = useLocation();
  const { client, viewer } = useGitHub();
  const login = useUser().login;
  const scope = useSyncExternalStore(subscribeScope, getScope, getScope);
  const [sessions, setSessions] = useState<SessionSummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [github, setGithub] = useState<OverviewGitHubFacts | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const req = useRef(0);

  const load = useCallback(() => {
    const id = ++req.current;
    setNow(Date.now());
    api
      .listSessions()
      .then((all) => {
        if (id !== req.current) return;
        setSessions(all);
        setError(null);
      })
      .catch((e) => id === req.current && setError(message(e)));
    if (!client || !viewer) {
      setGithub(null);
      return;
    }
    client
      .graphql<OverviewResponse>(OVERVIEW_QUERY, overviewVariables(viewer.login, scope.orgs, Date.now()))
      .then((res) => id === req.current && setGithub(parseOverview(res, viewer.login)))
      // Without GitHub the rows still show what the session list says.
      .catch(() => id === req.current && setGithub(null));
  }, [api, client, viewer, scope.orgs]);

  // A chat started a moment ago shows up on the next page.
  useEffect(load, [load, pathname]);

  useEffect(() => {
    const tick = () => {
      if (document.visibilityState === "visible") load();
    };
    const timer = window.setInterval(tick, POLL_MS);
    document.addEventListener("visibilitychange", tick);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", tick);
    };
  }, [load]);

  const facts = useMemo(() => (sessions ? statusFacts({ login, sessions, github, now }) : NO_FACTS), [login, sessions, github, now]);
  const value = useMemo(() => ({ sessions, error, facts, login, now, reload: load }), [sessions, error, facts, login, now, load]);
  return <ChatListContext.Provider value={value}>{children}</ChatListContext.Provider>;
}
