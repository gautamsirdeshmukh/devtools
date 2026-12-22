/**
 * Your chats (the phone's Chats tab): search, then the same grouped list as the sidebar (by
 * repository, status or recency, each row with the personality's frog, a status line and a mark).
 * The search box filters every chat, searches past chats on the server, and turns a pasted GitHub
 * issue or PR link into a jump to that item's chat.
 */
import { useEffect, useMemo, useState } from "react";
import { Link, useNavigate } from "react-router-dom";
import { IconArrowRight, IconEdit, IconSearch, IconX } from "@tabler/icons-react";
import { Button as AriaButton, Input, SearchField } from "react-aria-components";
import { useApi } from "../../api/ApiContext";
import type { SessionSearchHit } from "../../api/types";
import { relTime } from "../../lib/format";
import { ROUTES, sessionLink } from "../../lib/links";
import { kindLabel, type ParsedItem } from "../../lib/sessionId";
import { useAsync } from "../../lib/useAsync";
import { useIsPhone } from "../../lib/useIsPhone";
import { groupChats, listedSessions } from "../../shell/chatList";
import { useGrouping } from "../../shell/chatListPrefs";
import { useChatList } from "../../shell/ChatListData";
import { ChatTree, GroupingPicker } from "../../shell/ChatTree";
import { Button, EmptyState, Frog, Spinner } from "../../ui";
import { filterSessions, itemTargets, searchQuery, viewingFor } from "../strandly/filters";
import type { SessionNavState } from "../strandly/navState";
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
  const phone = useIsPhone();
  const { sessions, error, facts, login, now, reload } = useChatList();
  const grouping = useGrouping();
  const [query, setQuery] = useState("");

  // Typed text searches every chat, the team's too; otherwise the list is the sidebar's.
  const groups = useMemo(() => {
    if (!sessions) return [];
    const shown = query.trim() ? filterSessions(sessions, "all", query, login) : listedSessions(sessions, login);
    return groupChats(shown, grouping, facts, now);
  }, [sessions, query, login, grouping, facts, now]);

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
          <span className={classes.scope}>
            <GroupingPicker fullWidth={phone} />
          </span>
        </div>

        {targets.length > 0 ? (
          <div className={`${classes.list} ${classes.jumps}`}>
            {targets.map((t) => (
              <JumpRow key={t.sessionId} item={t} onOpen={() => openItem(t)} />
            ))}
          </div>
        ) : null}

        {search ? <SearchResults found={found} /> : null}

        {!sessions && !error ? (
          <div className={classes.quiet}>
            <Spinner label="Loading chats" /> Loading chats…
          </div>
        ) : !sessions ? (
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
        ) : groups.length === 0 ? (
          search ? null : query || targets.length ? (
            <div className={classes.quiet}>
              {targets.length ? "No chat for that item yet. Open it above to start one." : "No chats match that search."}
            </div>
          ) : (
            <EmptyState
              icon={<Frog size={44} />}
              title="No chats yet"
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
          <section className={classes.section} aria-label="Your chats">
            {search ? <h3 className={classes.sectionHead}>Your chats</h3> : null}
            <ChatTree groups={groups} label="Chats" variant="page" />
          </section>
        )}
      </div>
    </div>
  );
}
