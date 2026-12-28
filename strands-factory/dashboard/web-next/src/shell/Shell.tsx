/**
 * The app chrome: a sidebar on wide screens (New chat, Overview, GitHub, Schedules, your tasks
 * grouped by status, then you, the sun/moon and Settings) and a bottom tab bar on phones
 * (Tasks, Overview, GitHub, Schedules, Settings). A chat is full screen on a phone,
 * so the tab bar hides there. Pages own their own scrolling, or sit in `ScrollPage`.
 */
import { useMemo, type ReactNode } from "react";
import { Link, NavLink, useLocation } from "react-router-dom";
import { Link as AriaLink } from "react-aria-components";
import { IconAlertTriangle, IconClockHour4, IconEdit, IconHome, IconInfoCircle, IconLogin, IconRoute, IconSettings } from "@tabler/icons-react";
import { useDataSource, useFallback } from "../api/ApiContext";
import { useAuth } from "../auth/AuthContext";
import { useUser } from "../auth/auth";
import { ROUTES } from "../lib/links";
import { Count, Frog, Tip, Wordmark } from "../ui";
import { ThemeToggle } from "../ui/ThemeToggle";
import { DEFAULT_FILTER, filteredSessions, groupChats, isDefaultFilter } from "./chatList";
import { setFilter, useFilter } from "./chatListPrefs";
import { ChatListProvider, useChatList } from "./ChatListData";
import { ChatTree, SessionsHeader } from "./ChatTree";
import { useNeedsCount } from "./needsCount";
import classes from "./Shell.module.css";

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
export function sectionOf(pathname: string): "overview" | "chat" | "chats" | "github" | "schedules" | "pipelines" | "settings" | null {
  if (pathname === "/" || pathname === ROUTES.overview) return "overview";
  if (pathname === ROUTES.chats) return "chats";
  if (pathname === ROUTES.chat || pathname.startsWith(`${ROUTES.chat}/`)) return "chat";
  if (pathname.startsWith(ROUTES.github) || pathname.startsWith(ROUTES.issues) || pathname.startsWith(ROUTES.pulls)) return "github";
  if (pathname.startsWith(ROUTES.schedules)) return "schedules";
  if (pathname.startsWith(ROUTES.pipelines)) return "pipelines";
  if (pathname.startsWith(ROUTES.settings)) return "settings";
  return null;
}

/** The sessions the filter keeps, grouped by status; nothing until the list loads. */
function SidebarChats({ route }: { route: string }) {
  const { sessions, facts, login } = useChatList();
  const filter = useFilter();
  const groups = useMemo(
    () => (sessions ? groupChats(filteredSessions(sessions, filter, login), facts) : []),
    [sessions, login, filter, facts],
  );
  if (!sessions) return <div className={classes.chats} />;
  const filtered = !isDefaultFilter(filter);
  return (
    <div className={classes.chats}>
      <SessionsHeader />
      {groups.length ? (
        <div className={classes.chatScroll}>
          <ChatTree groups={groups} label="Tasks" selectedRoute={route} />
        </div>
      ) : filtered ? (
        <p className={classes.noChats}>
          No tasks match this filter.{" "}
          <button type="button" className={classes.resetFilter} onClick={() => setFilter(DEFAULT_FILTER)}>
            Show mine
          </button>
        </p>
      ) : (
        <p className={classes.noChats}>Your tasks show up here.</p>
      )}
    </div>
  );
}

export function Shell({ children }: { children: ReactNode }) {
  const location = useLocation();
  const section = sectionOf(location.pathname);
  const user = useUser();
  const { enabled: authEnabled, authenticated, login } = useAuth();
  const dataSource = useDataSource();
  const fallback = useFallback();
  const needs = useNeedsCount();
  // A live deployment that fell back to mock shows the misconfiguration alert instead.
  const demo = dataSource === "mock" && !fallback;
  const inChat = location.pathname.startsWith(`${ROUTES.chat}/`) || location.pathname === ROUTES.chat;
  const query = new URLSearchParams(location.search);
  // A chat and the schedule form own the phone's whole screen, so the tab bar steps aside.
  const noTabs = inChat || (section === "schedules" && (query.has("new") || query.has("edit")));

  const nav = (to: string, key: typeof section, icon: ReactNode, label: string, extra?: ReactNode) => (
    <NavLink to={to} className={`${classes.nav} ${section === key ? classes.on : ""}`} aria-current={section === key ? "page" : undefined}>
      {icon}
      <span>{label}</span>
      {extra}
    </NavLink>
  );

  return (
    <ChatListProvider>
      <div className={`${classes.app} ${noTabs ? classes.noTabs : ""}`}>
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
          {nav(ROUTES.pipelines, "pipelines", <IconRoute size={18} stroke={1.7} />, "Pipelines")}
          <SidebarChats route={location.pathname} />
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
              <IconAlertTriangle size={16} /> Misconfigured: the live backend was requested but no API base is configured, so this page
              shows fake data.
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
            <span>Tasks</span>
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
    </ChatListProvider>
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
