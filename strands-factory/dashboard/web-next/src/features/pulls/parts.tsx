/**
 * Building blocks shared by the GitHub section's four screens (pull requests and issues, list and
 * item): the page column, the section header with its Pull requests | Issues switch, search, list
 * rows and states, item headers, conversation entries, the comment box, Strandly's take and a toast.
 */
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  useSyncExternalStore,
  type CSSProperties,
  type ReactNode,
} from "react";
import { Button as AriaButton, Input, SearchField } from "react-aria-components";
import {
  IconAlertCircle,
  IconCheck,
  IconChevronDown,
  IconChevronLeft,
  IconExternalLink,
  IconRefresh,
  IconSearch,
  IconX,
} from "@tabler/icons-react";
import { useNavigate } from "react-router-dom";
import { Markdown } from "../../components/Markdown";
import { ALL } from "../../components/FilterChips";
import { itemSessionLink, ROUTES } from "../../lib/links";
import { relTimeAgo } from "../../lib/format";
import type { WorkProduct } from "../../types/workProduct";
import { Button, EmptyState, Frog, IconButton, Menu, Segmented, StatusMark, type Status } from "../../ui";
import { errorText, hueFor, longTimeAgo, personKind, verdictLabel, verdictTone, type TagSpec, type Tone } from "./view";
import classes from "./parts.module.css";

const PHONE_QUERY = "(max-width: 767.98px)";

function subscribePhone(onChange: () => void): () => void {
  const mq = window.matchMedia(PHONE_QUERY);
  mq.addEventListener("change", onChange);
  return () => mq.removeEventListener("change", onChange);
}

/** True on phone-width screens (the same breakpoint as the shell's tab bar). */
export function useIsPhone(): boolean {
  return useSyncExternalStore(subscribePhone, () => window.matchMedia(PHONE_QUERY).matches, () => false);
}

/** The scrolling page column. `resetKey` scrolls back to the top when it changes (a new item). */
export function GitHubPage({ children, resetKey }: { children: ReactNode; resetKey?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.scrollTo({ top: 0 });
  }, [resetKey]);
  return (
    <div className={classes.scroll} ref={ref}>
      <div className={classes.page}>{children}</div>
    </div>
  );
}

/** "GitHub" with the switch between the Pull requests and Issues lists (two routes). */
export function SectionHeader({ section, end }: { section: "pulls" | "issues"; end?: ReactNode }) {
  const navigate = useNavigate();
  return (
    <header className={classes.head}>
      <h1>GitHub</h1>
      <div className={classes.switch}>
        <Segmented
          label="Show"
          value={section}
          onChange={(v) => navigate(v === "pulls" ? ROUTES.pulls : ROUTES.issues, { replace: true })}
          options={[
            { value: "pulls", label: "Pull requests" },
            { value: "issues", label: "Issues" },
          ]}
        />
      </div>
      {end ? <div className={classes.headEnd}>{end}</div> : null}
    </header>
  );
}

export interface RepoOption {
  repo: string;
  label: string;
  count: number;
}

/** Search field with the repository picker at its end (shown when the results span repos). */
export function SearchBar({
  value,
  onChange,
  onSubmit,
  label,
  placeholder,
  repos,
  repo,
  onRepo,
}: {
  value: string;
  onChange: (v: string) => void;
  onSubmit?: (v: string) => void;
  label: string;
  placeholder: string;
  repos: readonly RepoOption[];
  repo: string | null;
  onRepo: (repo: string | null) => void;
}) {
  const current = repos.find((r) => r.repo === repo);
  return (
    <div className={classes.find}>
      <IconSearch size={17} stroke={1.8} aria-hidden />
      <SearchField aria-label={label} value={value} onChange={onChange} onSubmit={onSubmit} className={classes.findField}>
        <Input className={classes.findInput} placeholder={placeholder} />
        <AriaButton className={classes.clear} aria-label="Clear search">
          <IconX size={15} stroke={2} />
        </AriaButton>
      </SearchField>
      {repos.length > 1 || current ? (
        <Menu
          label="Repository"
          placement="bottom end"
          width={260}
          onAction={(id) => onRepo(id === ALL ? null : id)}
          items={[
            { id: ALL, label: "All repos", selected: !current },
            "separator",
            ...repos.map((r) => ({ id: r.repo, label: r.label, description: `${r.count} loaded`, selected: r.repo === repo })),
          ]}
          trigger={
            <AriaButton className={classes.repoBtn} aria-label={`Repository: ${current ? current.label : "all repos"}`}>
              <span>{current ? current.label : "All repos"}</span>
              <IconChevronDown size={14} stroke={2} aria-hidden />
            </AriaButton>
          }
        />
      ) : null}
    </div>
  );
}

/** The filter chip row's slot under the search (it scrolls sideways on phones). */
export function FilterSlot({ children }: { children: ReactNode }) {
  return <div className={classes.filters}>{children}</div>;
}

export function ListCard({ children }: { children: ReactNode }) {
  return <div className={classes.list}>{children}</div>;
}

/** Placeholder rows while a list loads. */
export function ListSkeleton({ label, rows = 5 }: { label: string; rows?: number }) {
  return (
    <div className={classes.list} role="status" aria-label={label}>
      {Array.from({ length: rows }, (_, i) => (
        <div key={i} className={classes.skelRow} aria-hidden>
          <span className={`${classes.skel} ${classes.skelDot}`} />
          <span>
            <span className={classes.skel} style={{ width: `${62 - ((i * 13) % 26)}%`, height: 12 }} />
            <span className={classes.skel} style={{ width: `${30 + ((i * 11) % 22)}%`, marginTop: 10 }} />
          </span>
        </div>
      ))}
    </div>
  );
}

/** Placeholder for an item page while it loads. */
export function DetailSkeleton({ label }: { label: string }) {
  const bar = (width: number | string, height: number, marginTop: number, radius?: number) => (
    <span className={classes.skel} style={{ width, height, marginTop, borderRadius: radius }} />
  );
  return (
    <div role="status" aria-label={label}>
      <div aria-hidden>
        {bar(150, 10, 4)}
        {bar("74%", 24, 16)}
        {bar("42%", 12, 16)}
        {bar(260, 36, 24, 10)}
        {bar("100%", 72, 24, 14)}
        {bar("100%", 120, 28, 14)}
      </div>
    </div>
  );
}

/** An empty or failed list, inside the list card so the page keeps its shape. */
export function ListMessage({ icon, title, children, action }: { icon?: ReactNode; title: string; children?: ReactNode; action?: ReactNode }) {
  return (
    <div className={classes.list}>
      <EmptyState icon={icon} title={title} action={action}>
        {children}
      </EmptyState>
    </div>
  );
}

/** Under a list: how much is loaded, and the Load more button. */
export function ListFoot({ children }: { children: ReactNode }) {
  return <div className={classes.listFoot}>{children}</div>;
}

/** A small colored tag with words (a state, a decision, a check outcome). */
export function Tag({ tone = "plain", children, className }: { tone?: Tone; children: ReactNode; className?: string }) {
  return <span className={[classes.tag, tone === "plain" ? "" : classes[`tone_${tone}`], className].filter(Boolean).join(" ")}>{children}</span>;
}

export function SpecTag({ spec, className }: { spec: TagSpec | null; className?: string }) {
  return spec ? (
    <Tag tone={spec.tone} className={className}>
      {spec.label}
    </Tag>
  ) : null;
}

/** A status mark that never spins (a list of running checks stays still). */
export function StillMark({ status, label }: { status: Status; label: string }) {
  return (
    <span className={classes.still}>
      <StatusMark status={status} label={label} />
    </span>
  );
}

export function DiffStat({ additions, deletions }: { additions: number; deletions: number }) {
  return (
    <span className={classes.stat}>
      <span className={classes.statAdd}>+{additions}</span> <span className={classes.statDel}>−{deletions}</span>
    </span>
  );
}

/** "by you", "by Strandly" with the frog, or "by <login>". */
export function Person({ login, viewer, prefix = "by" }: { login: string | null | undefined; viewer: string | null | undefined; prefix?: string }) {
  if (!login) return null;
  const kind = personKind(login, viewer);
  return (
    <span className={classes.by}>
      {prefix ? <span>{prefix}</span> : null}
      {kind === "agent" ? <Frog size={13} /> : null}
      <span>{kind === "agent" ? "Strandly" : kind === "you" ? "you" : login}</span>
    </span>
  );
}

/** A person's picture: the frog for Strandly, the GitHub avatar, or an initial when it can't load. */
function Avatar({ login, url, size = 30 }: { login: string | null | undefined; url?: string; size?: number }) {
  const [broken, setBroken] = useState(false);
  if (personKind(login, null) === "agent") return <Frog size={size - 2} />;
  const name = login || "ghost";
  const showImage = !!url && !broken;
  const style = {
    "--av": `${size}px`,
    background: showImage ? "var(--ui-hover)" : `oklch(0.52 0.1 ${hueFor(name)})`,
  } as CSSProperties;
  return (
    <span className={classes.avatar} style={style} aria-hidden>
      {showImage ? <img src={url} alt="" loading="lazy" onError={() => setBroken(true)} /> : name.slice(0, 1).toUpperCase()}
    </span>
  );
}

/** The back control above an item, with optional controls on the right. */
export function BackRow({ label, onBack, children }: { label: string; onBack: () => void; children?: ReactNode }) {
  return (
    <div className={classes.backRow}>
      <AriaButton className={classes.back} onPress={onBack}>
        <IconChevronLeft size={16} stroke={2} aria-hidden />
        {label}
      </AriaButton>
      {children ? <div className={classes.backEnd}>{children}</div> : null}
    </div>
  );
}

export function RefreshButton({ onPress, busy, isDisabled }: { onPress: () => void; busy?: boolean; isDisabled?: boolean }) {
  return (
    <IconButton label="Refresh" onPress={onPress} isDisabled={isDisabled} className={[classes.touch, busy ? classes.spinning : ""].filter(Boolean).join(" ")}>
      <IconRefresh size={17} stroke={1.8} />
    </IconButton>
  );
}

/** An external link that looks like a secondary button (opens in a new tab). */
export function LinkButton({ href, children, className, label }: { href: string; children?: ReactNode; className?: string; label?: string }) {
  return (
    <a className={[classes.linkBtn, className].filter(Boolean).join(" ")} href={href} target="_blank" rel="noopener noreferrer" aria-label={label}>
      <IconExternalLink size={15} stroke={1.8} aria-hidden />
      {children}
    </a>
  );
}

/** Opens the item's own conversation with Strandly, telling the chat which item the user came from. */
export function useAskStrandly(repo: string, kind: "pr" | "issue", number: number, url: string): () => void {
  const navigate = useNavigate();
  return useCallback(
    () => navigate(itemSessionLink(repo, kind, number), { state: { viewing: { type: kind, repo, number, url } } }),
    [navigate, repo, kind, number, url],
  );
}

export function AskStrandlyButton({ onPress, variant = "secondary", className }: { onPress: () => void; variant?: "primary" | "secondary"; className?: string }) {
  return (
    <Button variant={variant} onPress={onPress} className={className} icon={variant === "secondary" ? <Frog size={15} /> : undefined}>
      Ask Strandly
    </Button>
  );
}

/** Strandly's take on the item: its verdict and one-paragraph summary from the newest draft. */
export function TakeCard({ wp, children }: { wp: WorkProduct; children?: ReactNode }) {
  return (
    <section className={classes.take} aria-label="Strandly's take">
      <div className={classes.takeHead}>
        <Frog size={16} />
        <span>Strandly's take</span>
        <Tag tone={verdictTone(wp.verdict)}>{verdictLabel(wp.verdict)}</Tag>
        {wp.priority ? <Tag>{wp.priority}</Tag> : null}
        <small title={new Date(wp.updated_at).toLocaleString()}>{relTimeAgo(wp.updated_at)}</small>
      </div>
      {wp.tldr ? (
        <div className={classes.takeBody}>
          <Markdown text={wp.tldr} />
        </div>
      ) : null}
      {children ? <div className={classes.takeFoot}>{children}</div> : null}
    </section>
  );
}

export function TextButton({ onPress, children }: { onPress: () => void; children: ReactNode }) {
  return (
    <AriaButton className={classes.textBtn} onPress={onPress}>
      {children}
    </AriaButton>
  );
}

/** One entry in a conversation: who, when (linked to GitHub), an optional tag, then the body. */
export function Entry({
  login,
  avatarUrl,
  viewer,
  at,
  verb,
  url,
  tag,
  children,
}: {
  login: string | null | undefined;
  avatarUrl?: string;
  viewer: string | null | undefined;
  at: string;
  /** Words before the time ("opened this"); omitted for plain comments. */
  verb?: string;
  url?: string;
  tag?: ReactNode;
  children: ReactNode;
}) {
  const kind = personKind(login, viewer);
  const name = kind === "agent" ? "Strandly" : kind === "you" ? "You" : login || "ghost";
  const when = `${verb ? `${verb} ` : ""}${longTimeAgo(at)}`;
  return (
    <article className={classes.entry}>
      <Avatar login={login} url={avatarUrl} />
      <div style={{ minWidth: 0 }}>
        <div className={classes.entryHead}>
          <b>{name}</b>
          <span aria-hidden>·</span>
          {url ? (
            <a href={url} target="_blank" rel="noopener noreferrer" title={new Date(at).toLocaleString()}>
              {when}
            </a>
          ) : (
            <span title={new Date(at).toLocaleString()}>{when}</span>
          )}
          {tag}
        </div>
        <div className={classes.entryBody}>{children}</div>
      </div>
    </article>
  );
}

export function EntryEmpty({ children }: { children: ReactNode }) {
  return <p className={classes.entryEmpty}>{children}</p>;
}

/** Grows a textarea with its content (up to its CSS max-height). */
function useAutoGrow(value: string) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    el.style.height = "auto";
    el.style.height = `${el.scrollHeight}px`;
  }, [value]);
  return ref;
}

/**
 * The comment box. The text is the user's own and posts under their token; it clears while the post
 * is in flight and comes back with the error if the post fails. Pass `value`/`onChange` to keep a
 * draft across tab switches. Cmd or Ctrl + Enter sends.
 */
export function CommentBox({
  onSubmit,
  value,
  onChange,
  placeholder = "Write a comment",
  label = "Comment",
  submitLabel = "Comment",
  note = "Posts to GitHub as you",
  disabled,
  autoFocus,
  onCancel,
}: {
  onSubmit: (body: string) => Promise<void>;
  value?: string;
  onChange?: (v: string) => void;
  placeholder?: string;
  label?: string;
  submitLabel?: string;
  note?: ReactNode;
  disabled?: boolean;
  autoFocus?: boolean;
  onCancel?: () => void;
}) {
  const [own, setOwn] = useState("");
  const text = value ?? own;
  const setText = onChange ?? setOwn;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const ref = useAutoGrow(text);
  async function send() {
    const body = text.trim();
    if (!body || busy || disabled) return;
    setBusy(true);
    setError(null);
    setText("");
    try {
      await onSubmit(body);
    } catch (e) {
      setText(body);
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  }
  return (
    <div className={classes.composer}>
      <textarea
        ref={ref}
        rows={1}
        className={classes.composerInput}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if ((e.metaKey || e.ctrlKey) && e.key === "Enter") {
            e.preventDefault();
            void send();
          }
        }}
        placeholder={placeholder}
        aria-label={label}
        disabled={disabled}
        autoFocus={autoFocus}
      />
      <div className={classes.composerBar}>
        <span>{note}</span>
        <span style={{ display: "inline-flex", gap: 6 }}>
          {onCancel ? (
            <Button variant="ghost" size="sm" onPress={onCancel}>
              Cancel
            </Button>
          ) : null}
          <Button variant="secondary" size="sm" isDisabled={disabled || busy || !text.trim()} onPress={() => void send()}>
            {busy ? "Posting…" : submitLabel}
          </Button>
        </span>
      </div>
      {error ? (
        <div className={classes.composerError} role="alert">
          {error}
        </div>
      ) : null}
    </div>
  );
}

interface ToastState {
  id: number;
  message: string;
  kind: "ok" | "error";
}

/** A short confirmation or error at the bottom of the screen; the live region is always mounted. */
export function useToast(): [ReactNode, (message: string, kind?: "ok" | "error") => void] {
  const [toast, setToast] = useState<ToastState | null>(null);
  useEffect(() => {
    if (!toast) return;
    const h = setTimeout(() => setToast(null), toast.kind === "error" ? 6000 : 3200);
    return () => clearTimeout(h);
  }, [toast]);
  const show = useCallback((message: string, kind: "ok" | "error" = "ok") => setToast({ id: Date.now(), message, kind }), []);
  const node = (
    <div aria-live="polite">
      {toast ? (
        <div key={toast.id} className={`${classes.toast} ${toast.kind === "error" ? classes.toastError : ""}`} role={toast.kind === "error" ? "alert" : undefined}>
          {toast.kind === "error" ? <IconAlertCircle size={16} stroke={2} aria-hidden /> : <IconCheck size={16} stroke={2.2} aria-hidden />}
          {toast.message}
        </div>
      ) : null}
    </div>
  );
  return [node, show];
}

export { classes as partClasses };

/** `value`, settled for `ms` (a search box that queries as you pause typing). */
export function useDebounced<T>(value: T, ms: number): T {
  const [settled, setSettled] = useState(value);
  useEffect(() => {
    const h = setTimeout(() => setSettled(value), ms);
    return () => clearTimeout(h);
  }, [value, ms]);
  return settled;
}
