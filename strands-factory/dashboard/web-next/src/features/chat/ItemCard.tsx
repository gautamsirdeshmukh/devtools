/**
 * A pull request or issue a Strandly reply links to: a compact card under the reply, and the side
 * panel a card opens. Titles and states come from the GitHub issues API with the browser's token
 * (cached); without one the card shows the reference alone.
 */
import { useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import { IconChevronRight, IconExternalLink, IconX } from "@tabler/icons-react";
import { useGitHub } from "../../github/GitHubContext";
import { MOCK_UNAVAILABLE } from "../../github/types";
import { relTimeAgo } from "../../lib/format";
import { issueLink, pullLink } from "../../lib/links";
import { Markdown } from "../../components/Markdown";
import { Button, IconButton, Spinner, StatusPill } from "../../ui";
import { excerpt, itemKey, stateLabel, summarizeItem, type ItemState, type ItemSummary, type LinkedItem } from "./items";
import classes from "./ItemCard.module.css";

/** The in-app page for an item. */
export function itemPage(item: LinkedItem): string {
  return item.kind === "pr" ? pullLink(item.repo, item.number) : issueLink(item.repo, item.number);
}

const repoName = (repo: string) => repo.split("/")[1] ?? repo;
const kindName = (item: LinkedItem) => (item.kind === "pr" ? "Pull request" : "Issue");

interface SummaryState {
  data: ItemSummary | null;
  loading: boolean;
  error: string | null;
}

/** The item's summary from GitHub; `error` is null while loading and when it loaded. */
export function useItemSummary(item: LinkedItem | null): SummaryState {
  const { client } = useGitHub();
  const key = item ? itemKey(item) : null;
  const [state, setState] = useState<SummaryState & { key: string | null }>({ key: null, data: null, loading: false, error: null });
  useEffect(() => {
    if (!item || !client) return;
    let live = true;
    setState({ key, data: null, loading: true, error: null });
    client
      .rest<unknown>("GET", `/repos/${item.repo}/issues/${item.number}`)
      .then((raw) => live && setState({ key, data: summarizeItem(raw), loading: false, error: null }))
      .catch((e: unknown) => live && setState({ key, data: null, loading: false, error: e instanceof Error ? e.message : String(e) }));
    return () => {
      live = false;
    };
    // `key` names the item; the object itself is rebuilt on every render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [client, key]);
  if (!item) return { data: null, loading: false, error: null };
  if (!client) return { data: null, loading: false, error: MOCK_UNAVAILABLE };
  return state.key === key ? state : { data: null, loading: true, error: null };
}

function GitHubMark({ size = 16 }: { size?: number }) {
  return (
    <svg viewBox="0 0 16 16" width={size} height={size} fill="currentColor" aria-hidden>
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
    </svg>
  );
}

function StatePill({ state }: { state: ItemState }) {
  return <StatusPill status={state === "merged" ? "done" : "plain"}>{stateLabel(state)}</StatusPill>;
}

/** The card under a reply. `onOpen` opens the side panel; without it the card links to the item's page. */
export function ItemCard({ item, selected, onOpen }: { item: LinkedItem; selected?: boolean; onOpen?: (item: LinkedItem) => void }) {
  const navigate = useNavigate();
  const { data } = useItemSummary(item);
  const ref = `${repoName(item.repo)} #${item.number}`;
  return (
    <button
      type="button"
      className={`${classes.card} ${selected ? classes.selected : ""}`}
      onClick={() => (onOpen ? onOpen(item) : navigate(itemPage(item)))}
      aria-label={`${kindName(item)} ${item.repo}#${item.number}${data ? `: ${data.title}` : ""}`}
      aria-expanded={onOpen ? !!selected : undefined}
      data-item-card={itemKey(item)}
      title={item.url}
    >
      <span className={classes.src} aria-hidden>
        <GitHubMark size={16} />
      </span>
      <span className={classes.body}>
        <b>{data?.title ?? `${kindName(item)} #${item.number}`}</b>
        <small>
          {data ? <StatePill state={data.state} /> : null}
          <span className={classes.ref}>{data ? ref : item.repo}</span>
        </small>
      </span>
      <IconChevronRight size={16} stroke={1.8} className={classes.go} aria-hidden />
    </button>
  );
}

/** The side panel: the item's summary and the way to its page. */
export function ItemPanel({ item, onClose }: { item: LinkedItem; onClose: () => void }) {
  const navigate = useNavigate();
  const { data, loading, error } = useItemSummary(item);
  const meta = data
    ? [data.author ? `@${data.author}` : "", data.updatedAt ? `updated ${relTimeAgo(data.updatedAt)}` : "", data.comments ? `${data.comments} comment${data.comments === 1 ? "" : "s"}` : ""].filter(Boolean)
    : [];
  return (
    <aside className={classes.panel} aria-label={`${kindName(item)} ${item.repo}#${item.number}`} data-item-panel>
      <header className={classes.panelHead}>
        <span className={classes.src} aria-hidden>
          <GitHubMark size={15} />
        </span>
        <span className={classes.where}>
          {item.repo} #{item.number}
        </span>
        <IconButton label="Close" onPress={onClose} className={classes.close}>
          <IconX size={18} stroke={1.8} />
        </IconButton>
      </header>
      <div className={classes.panelBody}>
        <div className={classes.kind}>{kindName(item)}</div>
        <h2 className={classes.title}>{data?.title ?? `${kindName(item)} #${item.number}`}</h2>
        {data ? (
          <div className={classes.pills}>
            <StatePill state={data.state} />
            {data.labels.slice(0, 4).map((l) => (
              <StatusPill key={l} status="plain">
                {l}
              </StatusPill>
            ))}
          </div>
        ) : null}
        {meta.length ? <div className={classes.meta}>{meta.join(" · ")}</div> : null}
        {loading ? (
          <div className={classes.note}>
            <Spinner label="Loading the details" /> Loading the details…
          </div>
        ) : error ? (
          <p className={classes.note}>
            {error === MOCK_UNAVAILABLE ? "Add a GitHub token in Settings to see its title, state and description here." : `Couldn't load the details: ${error}`}
          </p>
        ) : data?.body ? (
          <div className={classes.excerpt}>
            <Markdown text={excerpt(data.body)} />
          </div>
        ) : data ? (
          <p className={classes.note}>No description.</p>
        ) : null}
        <div className={classes.actions}>
          <Button variant="primary" onPress={() => navigate(itemPage(item))}>
            Open
          </Button>
          <Button variant="secondary" href={item.url}>
            Open on GitHub <IconExternalLink size={14} stroke={1.8} aria-hidden />
          </Button>
        </div>
      </div>
    </aside>
  );
}
