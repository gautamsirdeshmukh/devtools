/**
 * The app chrome: a sidebar on wide screens (New chat, Overview, GitHub, Schedules, recent chats
 * and the link to all of them, you and Settings) and a bottom tab bar on phones (Chats, Overview, GitHub, Schedules, Settings).
 * A chat is full screen on a phone, so the tab bar hides there. Pages own their own scrolling, or sit in `ScrollPage`.
 */
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Link, NavLink, useLocation } from "react-router-dom";
import { Link as AriaLink } from "react-aria-components";
import { IconAlertTriangle, IconChevronRight, IconClockHour4, IconEdit, IconHome, IconInfoCircle, IconLogin, IconSettings } from "@tabler/icons-react";
import { useApi, useDataSource, useFallback } from "../api/ApiContext";
import type { SessionSummary } from "../api/types";
import { useAuth } from "../auth/AuthContext";
import { useUser } from "../auth/auth";
import { isOwnedBy, primaryLabel, sortByActivity } from "../features/strandly/filters";
import { ROUTES, sessionLink } from "../lib/links";
import { Count, DEFAULT_PERSONALITY, Frog, Tip, Wordmark, personality } from "../ui";
import { useThemeColorSync } from "../features/settings/themeColor";
import { ThemeToggle } from "../ui/ThemeToggle";
import { useNeedsCount } from "./needsCount";
import classes from "./Shell.module.css";

const RECENT_LIMIT = 8;

const DEMO_EXPLAINER = "No backend is connected. Chats, runs and schedules here are examples.";

/** Says the app is showing example data; it links to Settings, which explains where data comes from. */
function DemoBadge() {
  return (
    <Tip content={DEMO_EXPLAINER}>
      <AriaLink href={ROUTES.settings} className={classes.demoBadge} aria-label="Demo data">
        Demo data
      </AriaLink>
    </Tip>
  );
}

function GitHubMark({ size = 16 }: { size?: number }) {
  return (
    <svg viewBox="0 0 16 16" width={size} height={size} fill="currentColor" aria-hidden>
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
    </svg>
  );
}

/** Which section the path belongs to, for the active nav item. */
export function sectionOf(pathname: string): "overview" | "chat" | "chats" | "github" | "schedules" | "settings" | null {
  if (pathname === "/" || pathname === ROUTES.overview) return "overview";
  if (pathname === ROUTES.chats) return "chats";
  if (pathname === ROUTES.chat || pathname.startsWith(`${ROUTES.chat}/`)) return "chat";
  if (pathname.startsWith(ROUTES.github) || pathname.startsWith(ROUTES.issues) || pathname.startsWith(ROUTES.pulls)) return "github";
  if (pathname.startsWith(ROUTES.schedules)) return "schedules";
  if (pathname.startsWith(ROUTES.settings)) return "settings";
  return null;
}

/** Your recent chats for the sidebar: your sessions, newest activity first. */
function useRecentChats(login: string): SessionSummary[] {
  const api = useApi();
  const location = useLocation();
  const [rows, setRows] = useState<SessionSummary[]>([]);
  useEffect(() => {
    let live = true;
    api
      .listSessions(200)
      .then((all) => {
        if (!live) return;
        const mine = login ? all.filter((s) => isOwnedBy(s.session_id, login)) : all;
        setRows(sortByActivity(mine).slice(0, RECENT_LIMIT));
      })
      .catch(() => live && setRows([]));
    return () => {
      live = false;
    };
    // Refresh on navigation so a chat started a moment ago appears.
  }, [api, login, location.pathname]);
  return rows;
}

export function Shell({ children }: { children: ReactNode }) {
  useThemeColorSync();
  const location = useLocation();
  const section = sectionOf(location.pathname);
  const user = useUser();
  const { enabled: authEnabled, authenticated, login } = useAuth();
  const dataSource = useDataSource();
  const fallback = useFallback();
  const needs = useNeedsCount();
  const recents = useRecentChats(user.login);
  // A live deployment that fell back to mock shows the misconfiguration alert instead.
  const demo = dataSource === "mock" && !fallback;
  const inChat = location.pathname.startsWith(`${ROUTES.chat}/`) || location.pathname === ROUTES.chat;
  const activeChat = useMemo(() => decodeURIComponent(location.pathname.slice(ROUTES.chat.length + 1)), [location.pathname]);

  const nav = (to: string, key: typeof section, icon: ReactNode, label: string, extra?: ReactNode) => (
    <NavLink to={to} className={`${classes.nav} ${section === key ? classes.on : ""}`} aria-current={section === key ? "page" : undefined}>
      {icon}
      <span>{label}</span>
      {extra}
    </NavLink>
  );

  return (
    <div className={`${classes.app} ${inChat ? classes.inChat : ""}`}>
      <nav className={classes.sidebar} aria-label="Primary">
        <div className={classes.brandRow}>
          <Link to={ROUTES.overview} className={classes.brand} aria-label="Strandly, Overview">
            <Frog size={22} />
            <Wordmark height={14} className={classes.wordmark} />
          </Link>
          {demo ? <DemoBadge /> : null}
        </div>
        <Link to={ROUTES.chat} className={classes.newChat}>
          <IconEdit size={16} stroke={1.8} />
          New chat
        </Link>
        {nav(ROUTES.overview, "overview", <IconHome size={18} stroke={1.7} />, "Overview", needs ? <Count n={needs} /> : null)}
        {nav(ROUTES.pulls, "github", <GitHubMark />, "GitHub")}
        {nav(ROUTES.schedules, "schedules", <IconClockHour4 size={18} stroke={1.7} />, "Schedules")}
        {recents.length ? (
          <Link to={ROUTES.chats} className={classes.sectionHead}>
            Recent
          </Link>
        ) : null}
        <div className={classes.recents}>
          {recents.map((s) => (
            <Link
              key={s.session_id}
              to={sessionLink(s.session_id)}
              className={`${classes.recent} ${activeChat === s.session_id ? classes.on : ""}`}
              title={primaryLabel(s)}
            >
              {s.personality && s.personality !== DEFAULT_PERSONALITY ? <Frog size={14} color={personality(s.personality).color} /> : null}
              <span>{primaryLabel(s)}</span>
            </Link>
          ))}
          <Link to={ROUTES.chats} className={`${classes.recent} ${classes.allChats} ${section === "chats" ? classes.on : ""}`}>
            <span>All chats</span>
            <IconChevronRight size={14} stroke={1.8} aria-hidden />
          </Link>
        </div>
        <div className={classes.foot}>
          {authEnabled && !authenticated ? (
            <button type="button" className={classes.signIn} onClick={login}>
              <IconLogin size={16} /> Sign in
            </button>
          ) : (
            <span className={classes.who}>
              <span className={classes.avatar} aria-hidden>
                {(user.name || user.login || "?").slice(0, 1).toUpperCase()}
              </span>
              <span className={classes.whoText}>
                {user.login ? user.name || user.login : "Not connected"}
                <small>{user.login ? `@${user.login}` : "Add a GitHub token in Settings"}</small>
              </span>
            </span>
          )}
          <span className={classes.footActions}>
            <ThemeToggle />
            <NavLink to={ROUTES.settings} className={classes.gear} aria-label="Settings">
              <IconSettings size={18} stroke={1.7} />
            </NavLink>
          </span>
        </div>
      </nav>

      <main className={classes.main}>
        {dataSource === "mock" && fallback ? (
          <div className={classes.alert} role="alert">
            <IconAlertTriangle size={16} /> Misconfigured: the live backend was requested but no API base is configured, so
            this page shows fake data.
          </div>
        ) : null}
        {demo && !inChat ? (
          <div className={classes.demoLine}>
            <IconInfoCircle size={14} stroke={1.8} aria-hidden />
            <span>
              <b>Demo data.</b> Chats, runs and schedules are examples.
            </span>
          </div>
        ) : null}
        {children}
      </main>

      <nav className={classes.tabbar} aria-label="Primary">
        <NavLink to={ROUTES.chats} className={`${classes.tab} ${section === "chats" ? classes.on : ""}`}>
          <Frog size={22} />
          <span>Chats</span>
        </NavLink>
        <NavLink to={ROUTES.overview} className={`${classes.tab} ${section === "overview" ? classes.on : ""}`}>
          <IconHome size={22} stroke={1.7} />
          <span>Overview</span>
          {needs ? <span className={classes.tabCount}>{needs}</span> : null}
        </NavLink>
        <NavLink to={ROUTES.pulls} className={`${classes.tab} ${section === "github" ? classes.on : ""}`}>
          <GitHubMark size={20} />
          <span>GitHub</span>
        </NavLink>
        <NavLink to={ROUTES.schedules} className={`${classes.tab} ${section === "schedules" ? classes.on : ""}`}>
          <IconClockHour4 size={22} stroke={1.7} />
          <span>Schedules</span>
        </NavLink>
        <NavLink to={ROUTES.settings} className={`${classes.tab} ${section === "settings" ? classes.on : ""}`}>
          <IconSettings size={22} stroke={1.7} />
          <span>Settings</span>
        </NavLink>
      </nav>
    </div>
  );
}

/** A padded, scrolling column for screens that don't manage their own scrolling. */
export function ScrollPage({ children }: { children: ReactNode }) {
  return (
    <div className={classes.scrollPage}>
      <div className={classes.scrollPageInner}>{children}</div>
    </div>
  );
}
