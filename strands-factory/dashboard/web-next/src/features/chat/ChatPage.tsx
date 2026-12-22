/**
 * One chat, full height: a quiet header (the title, the personality picker, a "more" menu), the
 * conversation, and a side panel for a linked PR or issue that opens only when asked and narrows
 * the conversation instead of covering it. Router state carries `viewing` (the GitHub item the
 * user came from; it rides each turn), `firstMessage` and its `attachments` (sent once, then
 * stripped from history so a reload can't re-send them) and the personality a new chat started with.
 *
 * A task with an artifact shows it as the main surface, with the conversation in a panel beside it
 * that collapses (a sheet on phones). The conversation stays mounted in the same place in the tree
 * whichever layout shows, so switching never drops a streaming turn.
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { useLocation, useNavigate, useParams } from "react-router-dom";
import { IconChevronLeft, IconChevronUp, IconDots, IconLayoutSidebarRightCollapse, IconLink, IconMessage, IconPencil, IconX } from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import { ApiError } from "../../api/errors";
import type { SessionRun } from "../../api/types";
import { AgentChat, type AgentChatHandle } from "../../components/AgentChat";
import { ArtifactFrame } from "../../components/artifact/ArtifactFrame";
import { useArtifact } from "../../components/artifact/useArtifact";
import { SessionTitle, type SessionTitleHandle } from "../../components/SessionTitle";
import { ROUTES } from "../../lib/links";
import { isPortalSession, sessionLabel } from "../../lib/sessionId";
import { commitTitle, SESSION_TITLE_MAX_LEN } from "../../lib/sessionTitle";
import { useBack } from "../../lib/useBack";
import { Button, Frog, IconButton, Menu, personality, Sheet, TextField, type PersonalityId } from "../../ui";
import { showToast } from "../../ui/Toast";
import { primaryLabel } from "../strandly/filters";
import { readNavState, type SessionNavState } from "../strandly/navState";
import { itemPage, ItemPanel } from "./ItemCard";
import { itemKey, type LinkedItem } from "./items";
import { initialPersonality, isPersonalityId, latestRunPersonality, storedPersonality, storePersonality } from "./personality";
import { PersonalityPicker } from "./PersonalityPicker";
import { useIsPhone } from "../../lib/useIsPhone";
import classes from "./chat.module.css";

/** How often the header re-reads the title while a turn runs (the agent may set it mid-turn). */
const TITLE_POLL_MS = 15_000;

/**
 * The session's title (and, from the same read, its runs): read on mount, every TITLE_POLL_MS
 * while a turn runs and once when it ends; a rename is optimistic and a server read never
 * overwrites a save in flight.
 */
function useSessionTitle(sessionId: string, busy: boolean, report: (message: string) => void) {
  const api = useApi();
  const [title, setTitle] = useState<string | null>(null);
  const [runs, setRuns] = useState<SessionRun[] | null>(null);
  const saving = useRef(0);
  const refresh = useCallback(async () => {
    try {
      const snap = await api.loadSession(sessionId, { limit: 1 });
      if (!saving.current) setTitle(snap.title ?? null);
      setRuns(snap.runs ?? []);
    } catch {
      // keep what is shown; the next read retries
    }
  }, [api, sessionId]);
  useEffect(() => {
    void refresh();
    if (!busy) return;
    const timer = setInterval(() => void refresh(), TITLE_POLL_MS);
    return () => clearInterval(timer);
  }, [busy, refresh]);
  const rename = async (next: string) => {
    saving.current += 1;
    try {
      await commitTitle({ previous: title, next, apply: setTitle, save: (t) => api.renameSession(sessionId, t) });
    } catch (e) {
      report(
        e instanceof ApiError && e.status === 404
          ? "Send a first message before naming this chat."
          : "Couldn't rename the chat. The previous title is back.",
      );
    } finally {
      saving.current -= 1;
    }
  };
  return { title, rename, runs };
}

/**
 * What an untitled chat is called: the sidebar's label (its ask) once the session list has it,
 * else the first message this page opened with. Re-read whenever a turn ends.
 */
function useAskLabel(sessionId: string, busy: boolean, firstMessage: string | undefined): string | null {
  const api = useApi();
  const [label, setLabel] = useState<string | null>(null);
  useEffect(() => {
    if (busy) return;
    let live = true;
    api
      .listSessions(200)
      .then((all) => {
        const s = all.find((row) => row.session_id === sessionId);
        if (live && s && (s.description?.trim() || s.latest_prompt?.trim())) setLabel(primaryLabel(s));
      })
      .catch(() => {
        // keep the label shown; the next turn's end retries
      });
    return () => {
      live = false;
    };
  }, [api, sessionId, busy]);
  return label ?? firstMessage?.split(/\r?\n/).find((l) => l.trim())?.trim() ?? null;
}

/** True when a key event comes from an open menu, popover or dialog, which handles its own Escape. */
function inOverlay(target: EventTarget | null): boolean {
  return target instanceof Element && !!target.closest('[popover], [role="dialog"], [role="menu"], [role="listbox"]');
}

export function ChatPage() {
  const { sessionId = "" } = useParams();
  // Keyed so navigating chat → chat resets the captured router state (no stale first message).
  return <ChatView key={sessionId} sessionId={sessionId} />;
}

function ChatView({ sessionId }: { sessionId: string }) {
  const navigate = useNavigate();
  const goBack = useBack(ROUTES.chats);
  const location = useLocation();
  const phone = useIsPhone();
  // Captured once: the first message must survive the history rewrite below.
  const [initial] = useState(() => readNavState(location.state));
  const viewing = readNavState(location.state).viewing ?? initial.viewing;
  const [busy, setBusy] = useState(false);
  const chat = useRef<AgentChatHandle>(null);
  const titleEditor = useRef<SessionTitleHandle>(null);
  const { title, rename, runs } = useSessionTitle(sessionId, busy, (message) =>
    showToast({ id: "chat-rename", tone: "danger", message }),
  );

  // Personality: the new chat's choice, else this browser's for the session, else (once the
  // session is read) its latest run's. A pick is saved for the session and marked in the chat.
  const [persona, setPersona] = useState<PersonalityId>(() =>
    initialPersonality({ nav: initial.personality, stored: storedPersonality(sessionId) }),
  );
  const decided = useRef(isPersonalityId(initial.personality) || storedPersonality(sessionId) !== null);
  useEffect(() => {
    if (isPersonalityId(initial.personality)) storePersonality(sessionId, initial.personality);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (decided.current || !runs) return;
    decided.current = true;
    const fromRuns = latestRunPersonality(runs);
    if (fromRuns) setPersona(fromRuns);
  }, [runs]);
  const pickPersona = (next: PersonalityId) => {
    decided.current = true;
    if (next === persona) return;
    setPersona(next);
    storePersonality(sessionId, next);
    chat.current?.noteSwitch(next);
  };

  // Strip `firstMessage` from the history entry: AgentChat sends it once; a reload must not repeat it.
  useEffect(() => {
    if (initial.firstMessage || initial.attachments) {
      const kept: SessionNavState | undefined = viewing ? { viewing } : undefined;
      navigate(location.pathname, { replace: true, state: kept });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // A linked PR or issue: the side panel on wide screens, its page on phones.
  const [openItem, setOpenItem] = useState<LinkedItem | null>(null);
  const phoneRef = useRef(phone);
  phoneRef.current = phone;
  const onOpenItem = useCallback(
    (item: LinkedItem) => {
      if (phoneRef.current) navigate(itemPage(item));
      else setOpenItem((prev) => (prev && itemKey(prev) === itemKey(item) ? null : item));
    },
    [navigate],
  );
  // Closing hands focus back to the card that opened the panel when focus was in the panel (or lost).
  const closeItem = useCallback(() => {
    const key = openItem ? itemKey(openItem) : null;
    const active = document.activeElement;
    const inPanel = !active || active === document.body || !!active.closest(`[data-item-panel]`);
    setOpenItem(null);
    if (key && inPanel) {
      requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-item-card="${CSS.escape(key)}"]`)?.focus());
    }
  }, [openItem]);
  useEffect(() => {
    if (!openItem) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented && !inOverlay(e.target)) closeItem();
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [openItem, closeItem]);

  // The task's artifact, when it has one: the main surface, with the chat beside it.
  const art = useArtifact(sessionId, busy);
  const task = art.artifact ?? null;
  const shown = art.version !== null && art.viewing ? art.viewing.latest : task?.latest;
  const [chatOpen, setChatOpen] = useState(true);
  const [sheetOpen, setSheetOpen] = useState(false);
  const voice = personality(persona);
  useEffect(() => {
    if (!sheetOpen) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !e.defaultPrevented && !inOverlay(e.target)) setSheetOpen(false);
    };
    document.addEventListener("keydown", onKey);
    return () => document.removeEventListener("keydown", onKey);
  }, [sheetOpen]);

  const [renaming, setRenaming] = useState<string | null>(null);
  const ask = useAskLabel(sessionId, busy, initial.firstMessage);
  const fallback = ask ?? (isPortalSession(sessionId) ? "New chat" : sessionLabel(sessionId));

  const copyLink = async () => {
    try {
      await navigator.clipboard.writeText(window.location.href);
      showToast({ id: "chat-link", message: "Link copied", timeout: 2600 });
    } catch {
      showToast({ id: "chat-link", tone: "warning", message: "Couldn't copy the link. Copy it from the address bar instead." });
    }
  };
  const onMore = (id: string) => {
    if (id === "copy") void copyLink();
    else if (id === "rename") {
      // After the menu has closed and handed focus back to its button, so the editor keeps it.
      const open = () => (phone ? setRenaming(title ?? "") : titleEditor.current?.edit());
      requestAnimationFrame(() => requestAnimationFrame(open));
    }
  };

  const header = (
        <header className={classes.head}>
          <div className={classes.left}>
            {phone ? (
              <IconButton label="Back to chats" onPress={goBack}>
                <IconChevronLeft size={22} stroke={1.8} />
              </IconButton>
            ) : (
              <SessionTitle ref={titleEditor} title={title} fallback={fallback} hint={sessionId} onRename={(next) => void rename(next)} />
            )}
          </div>
          <PersonalityPicker value={persona} onChange={pickPersona} />
          <div className={classes.right}>
            {task && !phone && !chatOpen ? (
              <IconButton label="Show the chat" onPress={() => setChatOpen(true)}>
                <IconMessage size={19} stroke={1.8} />
              </IconButton>
            ) : null}
            <Menu
              label="Chat actions"
              placement="bottom end"
              trigger={
                <IconButton label="More">
                  <IconDots size={20} stroke={1.8} />
                </IconButton>
              }
              items={[
                { id: "copy", label: "Copy link", icon: <IconLink size={16} stroke={1.8} /> },
                { id: "rename", label: "Rename", icon: <IconPencil size={16} stroke={1.8} /> },
              ]}
              onAction={onMore}
            />
          </div>
        </header>
  );

  const chatClass = !task ? classes.col : phone ? classes.sheet : classes.panel;
  return (
    <div className={classes.page}>
      {task && shown ? (
        <section className={classes.task} aria-label="Task">
          {header}
          <div className={classes.artWrap}>
            <ArtifactFrame
              page={shown}
              versions={task.versions}
              isLatest={shown.version === task.latest.version}
              onSelectVersion={art.select}
              onAction={(a) => {
                chat.current?.sendAction(a.message);
                if (phone) setSheetOpen(true);
              }}
              busy={busy}
              compact={phone}
            />
          </div>
          {phone ? (
            <button type="button" className={classes.chatBar} onClick={() => setSheetOpen(true)} aria-haspopup="dialog">
              <Frog color={voice.color} size={24} />
              <span>Chat with {voice.name}</span>
              {busy ? <span className={classes.chatBusy}>Working</span> : null}
              <IconChevronUp size={18} stroke={1.8} aria-hidden />
            </button>
          ) : null}
        </section>
      ) : null}
      <div
        className={chatClass}
        data-open={(phone ? sheetOpen : chatOpen) || undefined}
        {...(task && phone ? { role: "dialog", "aria-modal": sheetOpen, "aria-label": `Chat with ${voice.name}`, inert: !sheetOpen } : {})}
        {...(task && !phone ? { "aria-label": "Chat", role: "complementary", hidden: !chatOpen } : {})}
      >
        {task ? (
          <div className={classes.panelHead}>
            <IconMessage size={18} stroke={1.8} aria-hidden />
            <b>Chat</b>
            {phone ? (
              <IconButton label="Close the chat" onPress={() => setSheetOpen(false)}>
                <IconX size={19} stroke={1.8} />
              </IconButton>
            ) : (
              <IconButton label="Hide the chat" onPress={() => setChatOpen(false)}>
                <IconLayoutSidebarRightCollapse size={19} stroke={1.8} />
              </IconButton>
            )}
          </div>
        ) : null}
        {task ? null : header}
        <AgentChat
          ref={chat}
          sessionId={sessionId}
          layout="fill"
          initialMessage={initial.firstMessage}
          initialAttachments={initial.attachments}
          onBusyChange={setBusy}
          invocationContext={{ surface: "maintainer-portal", view: "chat", viewing }}
          personality={persona}
          onOpenItem={onOpenItem}
          openItemKey={openItem ? itemKey(openItem) : null}
        />
      </div>
      {openItem && !phone ? <ItemPanel item={openItem} onClose={closeItem} /> : null}
      <Sheet isOpen={renaming !== null} onOpenChange={(open) => !open && setRenaming(null)} title="Rename chat">
        <form
          className={classes.renameForm}
          onSubmit={(e) => {
            e.preventDefault();
            if (renaming !== null) void rename(renaming);
            setRenaming(null);
          }}
        >
          <TextField
            aria-label="Chat title"
            value={renaming ?? ""}
            onChange={(v) => setRenaming(v.slice(0, SESSION_TITLE_MAX_LEN))}
            placeholder={fallback}
            autoFocus
          />
          <div className={classes.renameActions}>
            <Button variant="ghost" onPress={() => setRenaming(null)}>
              Cancel
            </Button>
            <Button variant="primary" type="submit">
              Save
            </Button>
          </div>
        </form>
      </Sheet>
    </div>
  );
}
