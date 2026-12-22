/**
 * Your chats (the phone's Chats tab): search, Mine or All, and one calm row per chat with its
 * title, a one-line preview, when it was last active and, when it isn't the default voice, the
 * personality's frog. The search box filters the list, searches past chats on the server, and
 * turns a pasted GitHub issue or PR link into a jump to that item's chat.
 */
import { useEffect, useMemo, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { IconArrowRight, IconEdit, IconSearch, IconX } from "@tabler/icons-react";
import { Button as AriaButton, Input, SearchField } from "react-aria-components";
import { useApi } from "../../api/ApiContext";
import type { SessionSearchHit, SessionSummary } from "../../api/types";
import { useUser } from "../../auth/auth";
import { relTime } from "../../lib/format";
import { ROUTES, sessionLink } from "../../lib/links";
import { kindLabel, type ParsedItem } from "../../lib/sessionId";
import { useAsync } from "../../lib/useAsync";
import { Button, EmptyState, Frog, personality, Segmented, Spinner, StatusMark } from "../../ui";
import {
  defaultScope,
  filterSessions,
  itemTargets,
  pageWindow,
  primaryLabel,
  searchQuery,
  secondaryText,
  SESSIONS_PAGE_SIZE,
  viewingFor,
  type SessionScope,
} from "../strandly/filters";
import type { SessionNavState } from "../strandly/navState";
import { isPersonalityId } from "./personality";
import { useIsPhone } from "../../lib/useIsPhone";
import classes from "./chats.module.css";

const SEARCH_DEBOUNCE_MS = 350;

function useDebounced<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return settled;
}

const firstLine = (text: string | null | undefined) => (text ?? "").split(/\r?\n/).find((l) => l.trim())?.trim() ?? "";

/** The row's preview: what Strandly said last, else the ask that started the chat. */
export function previewOf(session: SessionSummary): string {
  if (session.last_status === "failed" && session.error) return firstLine(session.error);
  return firstLine(session.result_summary) || secondaryText(session);
}

function ChatRow({ session }: { session: SessionSummary }) {
  const voice = isPersonalityId(session.personality) && session.personality !== "strandly" ? personality(session.personality) : null;
  const status = session.last_status;
  const preview = previewOf(session);
  return (
    <Link to={sessionLink(session.session_id)} className={classes.row}>
      <span className={classes.rowMain}>
        <span className={classes.rowTop}>
          {voice ? <Frog color={voice.color} size={16} label={voice.name} /> : null}
          <b className={classes.rowTitle}>{primaryLabel(session)}</b>
          <span className={classes.rowEnd}>
            {status === "running" ? <StatusMark status="running" label="Running" /> : status === "failed" ? <StatusMark status="failed" label="Last run failed" /> : null}
            {session.last_activity ? <span className={classes.time}>{relTime(session.last_activity)}</span> : null}
          </span>
        </span>
        {preview ? <span className={classes.rowPreview}>{preview}</span> : null}
      </span>
    </Link>
  );
}

/** Past-chat search matches: title (else id), the matching line, and when it was last active. */
export function SearchResults({
  found,
}: {
  found: { data: SessionSearchHit[] | null; loading: boolean; error: string | null };
}) {
  return (
    <section className={classes.section} role="region" aria-label="Past session search results" aria-live="polite">
      <h3 className={classes.sectionHead}>Search results</h3>
      {found.loading ? (
        <div className={classes.quiet}>
          <Spinner label="Searching past chats" /> Searching past chats…
        </div>
      ) : found.error ? (
        <div className={`${classes.quiet} ${classes.failed}`} role="alert">
          Couldn't search: {found.error}
        </div>
      ) : !found.data?.length ? (
        <div className={classes.quiet}>No past chats match.</div>
      ) : (
        <div className={classes.list}>
          {found.data.map((h) => (
            <Link key={h.session_id} to={sessionLink(h.session_id)} className={classes.row}>
              <span className={classes.rowMain}>
                <span className={classes.rowTop}>
                  <b className={classes.rowTitle}>{h.title || h.session_id}</b>
                  {h.last_activity ? <span className={`${classes.rowEnd} ${classes.time}`}>{relTime(h.last_activity)}</span> : null}
                </span>
                <span className={classes.rowPreview}>{h.snippet}</span>
              </span>
            </Link>
          ))}
        </div>
      )}
    </section>
  );
}

/** The "jump to this item's chat" row the search box grows when its text names a GitHub item. */
function JumpRow({ item, onOpen }: { item: ParsedItem; onOpen: () => void }) {
  return (
    <button type="button" className={`${classes.row} ${classes.jump}`} onClick={onOpen}>
      <span className={classes.rowMain}>
        <b className={classes.rowTitle}>
          Open the chat for {item.repo}#{item.number}
        </b>
        <span className={classes.rowPreview}>{kindLabel(item.kind)}</span>
      </span>
      <IconArrowRight size={18} stroke={1.8} className={classes.go} aria-hidden />
    </button>
  );
}

export function ChatsPage() {
  const api = useApi();
  const navigate = useNavigate();
  const login = useUser().login || null;
  const phone = useIsPhone();
  const { data, loading, error, reload } = useAsync(() => api.listSessions(), []);

  // Mine when we know who is looking; the user's own pick sticks, except Mine once the login is gone.
  const [picked, setPicked] = useState<SessionScope | null>(null);
  const scope = picked && (picked !== "mine" || login) ? picked : defaultScope(login);
  const [query, setQuery] = useState("");

  // Filter the whole fetched set, then render a window of it (GET /api/sessions has no cursor).
  const sessions = useMemo(() => filterSessions(data ?? [], scope, query, login), [data, scope, query, login]);
  const [shown, setShown] = useState(SESSIONS_PAGE_SIZE);
  useEffect(() => setShown(SESSIONS_PAGE_SIZE), [scope, query, login, data]);
  const visible = useMemo(() => pageWindow(sessions, shown), [sessions, shown]);

  const targets = useMemo(() => itemTargets(query), [query]);
  const debounced = useDebounced(query, SEARCH_DEBOUNCE_MS);
  const search = searchQuery(query) ? searchQuery(debounced) : null; // cleared text hides at once
  const found = useAsync(() => (search ? api.searchSessions(search, 10) : Promise.resolve([])), [search]);
  const openItem = (item: ParsedItem) => {
    const state: SessionNavState = { viewing: viewingFor(item) };
    navigate(sessionLink(item.sessionId), { state });
  };

  return (
    <div className={classes.page}>
      <div className={classes.inner}>
        <header className={classes.header}>
          <h1>Chats</h1>
          <Button variant="primary" icon={<IconEdit size={16} stroke={1.8} />} onPress={() => navigate(ROUTES.chat)}>
            New chat
          </Button>
        </header>

        <div className={classes.tools}>
          <SearchField
            aria-label="Search chats"
            value={query}
            onChange={setQuery}
            onSubmit={() => targets[0] && openItem(targets[0])}
            className={classes.search}
          >
            <IconSearch size={17} stroke={1.8} className={classes.searchIcon} aria-hidden />
            <Input
              className={classes.searchInput}
              placeholder="Search, or paste a GitHub link"
              autoCapitalize="none"
              autoCorrect="off"
              spellCheck={false}
            />
            <AriaButton className={classes.clear} aria-label="Clear">
              <IconX size={15} stroke={2} />
            </AriaButton>
          </SearchField>
          {login ? (
            <span className={classes.scope}>
              <Segmented
                label="Whose chats"
                fullWidth={phone}
                value={scope === "mine" ? "mine" : "all"}
                onChange={(v) => setPicked(v)}
                options={[
                  { value: "mine", label: "Mine" },
                  { value: "all", label: "All" },
                ]}
              />
            </span>
          ) : null}
        </div>

        {targets.length > 0 ? (
          <div className={`${classes.list} ${classes.jumps}`}>
            {targets.map((t) => (
              <JumpRow key={t.sessionId} item={t} onOpen={() => openItem(t)} />
            ))}
          </div>
        ) : null}

        {search ? <SearchResults found={found} /> : null}

        {loading ? (
          <div className={classes.quiet}>
            <Spinner label="Loading chats" /> Loading chats…
          </div>
        ) : error ? (
          <EmptyState
            title="Couldn't load your chats"
            action={
              <Button variant="secondary" onPress={reload}>
                Try again
              </Button>
            }
          >
            {error}
          </EmptyState>
        ) : sessions.length === 0 ? (
          search ? null : query || targets.length ? (
            <div className={classes.quiet}>
              {targets.length ? "No chat for that item yet. Open it above to start one." : "No chats match that search."}
            </div>
          ) : (
            <EmptyState
              icon={<Frog size={44} />}
              title={scope === "mine" ? "No chats yet" : "Nothing here yet"}
              action={
                <Button variant="primary" onPress={() => navigate(ROUTES.chat)}>
                  New chat
                </Button>
              }
            >
              Ask Strandly about a PR, an issue or a failing build, or start a new task.
            </EmptyState>
          )
        ) : (
          <section className={classes.section} aria-label={scope === "mine" ? "Your chats" : "All chats"}>
            {search ? <h3 className={classes.sectionHead}>{scope === "mine" ? "Your chats" : "All chats"}</h3> : null}
            <div className={classes.list}>
              {visible.rows.map((s) => (
                <ChatRow key={s.session_id} session={s} />
              ))}
            </div>
            {visible.remaining > 0 ? (
              <div className={classes.more}>
                <Button variant="secondary" onPress={() => setShown((n) => n + SESSIONS_PAGE_SIZE)}>
                  Show {visible.nextStep} more
                </Button>
              </div>
            ) : null}
          </section>
        )}
      </div>
    </div>
  );
}
