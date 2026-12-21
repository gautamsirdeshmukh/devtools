/**
 * /issues: open issues across the scoped orgs, newest-updated first. One GraphQL `search(type:
 * ISSUE)` per page (30 rows, cursor Load more). The filter (All / Involved / Assigned / Mine /
 * Mentioned / Untriaged) and the search text go into the search string; the repository picker
 * narrows the loaded rows. The filter persists in sessionStorage. First pages come from the GitHub
 * read cache (10 minutes), so coming back is instant; Refresh bypasses it.
 */
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { IconAlertCircle, IconCircleDot } from "@tabler/icons-react";
import { Link } from "react-router-dom";
import { FilterChips } from "../../components/FilterChips";
import { LabelPill } from "../../components/LabelPill";
import { NoTokenState } from "../../components/NoTokenState";
import { useGitHub } from "../../github/GitHubContext";
import { relTime } from "../../lib/format";
import { issueLink } from "../../lib/links";
import { getScope, subscribeScope } from "../../lib/scope";
import { Button } from "../../ui";
import {
  FilterSlot,
  GitHubPage,
  ListCard,
  ListFoot,
  ListMessage,
  ListSkeleton,
  Person,
  RefreshButton,
  SearchBar,
  SectionHeader,
  StillMark,
  Tag,
  partClasses as classes,
  useDebounced,
} from "../pulls/parts";
import { errorText, isMockUnavailable, plural, tokenProblem } from "../pulls/view";
import {
  buildIssueSearch,
  fetchIssuePage,
  ISSUE_FILTERS,
  mergeRows,
  repoChipLabel,
  repoFacets,
  rowKey,
  type IssueFilter,
  type IssueRow,
} from "./data";

const FILTER_KEY = "strandly.issues.filter";

const EMPTY_TEXT: Record<IssueFilter, string> = {
  all: "Nothing is open in your orgs right now.",
  involved: "Nothing open involves you.",
  assigned: "Nothing is assigned to you.",
  mine: "You have no open issues.",
  mentioned: "Nothing open mentions you.",
  untriaged: "Every open issue has a label.",
};

function readSavedFilter(): IssueFilter | null {
  try {
    const v = sessionStorage.getItem(FILTER_KEY);
    return ISSUE_FILTERS.some((f) => f.value === v) ? (v as IssueFilter) : null;
  } catch {
    return null;
  }
}
function saveFilter(f: IssueFilter): void {
  try {
    sessionStorage.setItem(FILTER_KEY, f);
  } catch {
    // storage unavailable: the choice just doesn't persist
  }
}

function IssueRowItem({ row, viewer, repoLabel }: { row: IssueRow; viewer: string | null; repoLabel: string }) {
  const mine = !!viewer && row.assignees.some((a) => a.login === viewer);
  return (
    <Link to={issueLink(row.repo, row.number)} className={classes.row}>
      <span className={classes.rowMark}>
        <StillMark status="none" label="Open issue" />
      </span>
      <span style={{ minWidth: 0 }}>
        <span className={classes.rowTitle}>{row.title}</span>
        <span className={classes.rowMeta}>
          <span className={classes.nowrap}>
            {repoLabel} #{row.number}
          </span>
          <Person login={row.author?.login} viewer={viewer} />
          {row.labels.length ? row.labels.slice(0, 4).map((l) => <LabelPill key={l.name} label={l} />) : <Tag>Untriaged</Tag>}
          {row.commentCount > 0 ? <span className={classes.nowrap}>{plural(row.commentCount, "comment")}</span> : null}
          {mine ? <Tag tone="needs">Assigned to you</Tag> : null}
        </span>
      </span>
      <span className={classes.rowEnd}>
        <span title={new Date(row.updatedAt).toLocaleString()}>{relTime(row.updatedAt)}</span>
      </span>
    </Link>
  );
}

export function IssuesPage() {
  const { client, viewer, validating, tokenError } = useGitHub();
  const scope = useSyncExternalStore(subscribeScope, getScope, getScope);

  const [savedFilter, setSavedFilter] = useState<IssueFilter | null>(readSavedFilter);
  // Default: Involved once we know who the viewer is, else All.
  const wanted: IssueFilter = savedFilter ?? (viewer ? "involved" : "all");
  // A viewer-dependent choice (saved earlier) means All while there's no viewer to resolve `<me>`.
  const filter: IssueFilter = !viewer && ISSUE_FILTERS.find((f) => f.value === wanted)?.needsViewer ? "all" : wanted;
  const [text, setText] = useState("");
  const debounced = useDebounced(text, 300);
  const [applied, setApplied] = useState("");
  useEffect(() => setApplied(debounced.trim()), [debounced]);
  const [repo, setRepo] = useState<string | null>(null);

  const q = useMemo(
    () => buildIssueSearch({ orgs: scope.orgs, filter, login: viewer?.login, text: applied }),
    [scope.orgs, filter, viewer?.login, applied],
  );

  const [rows, setRows] = useState<IssueRow[]>([]);
  const [total, setTotal] = useState(0);
  const [cursor, setCursor] = useState<string | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [more, setMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The demo client answers every read with "no data": that is the no-token state, not a failure.
  const [unavailable, setUnavailable] = useState(false);
  const reqId = useRef(0);
  // Whether the first page on screen was fetched fresh: its cursor pages must be too, or a cached
  // page 2 from minutes ago would be stitched under a just-refreshed page 1.
  const freshPages = useRef(false);

  // First page. `fresh` (Refresh) bypasses the read cache and keeps the current rows on screen
  // while it loads; a query change drops them and shows the loading rows.
  const load = useCallback(
    (fresh: boolean) => {
      if (!client) return;
      const id = ++reqId.current;
      freshPages.current = fresh;
      setError(null);
      if (fresh) setRefreshing(true);
      else {
        setLoading(true);
        setRows([]);
        setRepo(null);
      }
      // A page request from the previous query may still be in flight; its generation-guarded
      // cleanup will never run for us, so reset paging state here.
      setMore(false);
      setCursor(null);
      setHasMore(false);
      fetchIssuePage(client, q, null, { fresh })
        .then((p) => {
          if (id !== reqId.current) return;
          setUnavailable(false);
          setRows(p.rows);
          setTotal(p.total);
          setCursor(p.endCursor);
          setHasMore(p.hasNextPage);
        })
        .catch((e: unknown) => {
          if (id !== reqId.current) return;
          if (isMockUnavailable(e)) setUnavailable(true);
          else setError(errorText(e));
        })
        .finally(() => {
          if (id !== reqId.current) return;
          setLoading(false);
          setRefreshing(false);
        });
    },
    [client, q],
  );

  // Whenever the query (or client) changes. Wait for token validation so a viewer-based filter
  // doesn't fire once as All and once as Involved.
  useEffect(() => {
    if (!client || validating) return;
    load(false);
  }, [load, client, validating]);

  const loadMore = useCallback(() => {
    if (!client || !cursor || more) return;
    const id = reqId.current;
    setMore(true);
    fetchIssuePage(client, q, cursor, { fresh: freshPages.current })
      .then((p) => {
        if (id !== reqId.current) return;
        setRows((r) => mergeRows(r, p.rows));
        setCursor(p.endCursor);
        setHasMore(p.hasNextPage);
      })
      .catch((e: unknown) => id === reqId.current && setError(errorText(e)))
      .finally(() => id === reqId.current && setMore(false));
  }, [client, cursor, more, q]);

  const facets = useMemo(() => repoFacets(rows), [rows]);
  const repoOptions = useMemo(() => facets.map((f) => ({ repo: f.repo, label: repoChipLabel(f.repo, facets), count: f.count })), [facets]);
  const visible = useMemo(() => (repo ? rows.filter((r) => r.repo === repo) : rows), [rows, repo]);

  function pickFilter(f: IssueFilter) {
    setSavedFilter(f);
    saveFilter(f);
  }

  const noAccess = !client || unavailable;
  const badToken = !!tokenError && !viewer && !validating;
  const busy = loading || validating;
  const login = viewer?.login ?? null;

  let body;
  if (busy) body = <ListSkeleton label="Loading issues" />;
  else if (error && rows.length === 0)
    body = (
      <ListMessage
        icon={<IconAlertCircle size={26} stroke={1.6} />}
        title="Couldn't load issues"
        action={
          <Button variant="secondary" onPress={() => load(true)}>
            Try again
          </Button>
        }
      >
        {error}
      </ListMessage>
    );
  else if (visible.length === 0)
    body = (
      <ListMessage
        icon={<IconCircleDot size={26} stroke={1.6} />}
        title="No open issues"
        action={
          applied ? (
            <Button variant="secondary" onPress={() => setText("")}>
              Clear search
            </Button>
          ) : undefined
        }
      >
        {applied ? `Nothing open matches “${applied}”.` : EMPTY_TEXT[filter]}
      </ListMessage>
    );
  else
    body = (
      <ListCard>
        {visible.map((r) => (
          <IssueRowItem key={rowKey(r)} row={r} viewer={login} repoLabel={repoChipLabel(r.repo, facets)} />
        ))}
      </ListCard>
    );

  return (
    <GitHubPage>
      <SectionHeader
        section="issues"
        end={noAccess || badToken ? null : <RefreshButton onPress={() => load(true)} busy={refreshing} isDisabled={busy} />}
      />
      {badToken ? (
        <NoTokenState title="GitHub didn't accept your token" message={tokenProblem(tokenError ?? "")} action="Update your GitHub token" />
      ) : noAccess ? (
        <NoTokenState message="Add a GitHub token to search and triage the open issues in your orgs." />
      ) : (
        <>
          <SearchBar
            label="Search issues"
            placeholder="Search issues"
            value={text}
            onChange={setText}
            onSubmit={(v) => setApplied(v.trim())}
            repos={repoOptions}
            repo={repo}
            onRepo={setRepo}
          />
          <FilterSlot>
            <FilterChips<IssueFilter>
              value={filter}
              onChange={pickFilter}
              ariaLabel="Filter issues"
              options={ISSUE_FILTERS.filter((f) => !f.needsViewer || viewer).map((f) => ({ value: f.value, label: f.label, title: f.hint }))}
            />
          </FilterSlot>
          {body}
          {!busy && visible.length > 0 ? (
            <ListFoot>
              <span>
                {repo ? `${plural(visible.length, "issue")} in this repository · ` : ""}
                Showing {rows.length} of {total}
              </span>
              {error ? <span role="alert">{error}</span> : null}
              {hasMore && !repo ? (
                <Button variant="ghost" onPress={loadMore} isDisabled={more}>
                  {more ? "Loading…" : "Load more"}
                </Button>
              ) : null}
              {hasMore && repo ? <span>The repository filter covers loaded results. Clear it to load more.</span> : null}
            </ListFoot>
          ) : null}
        </>
      )}
    </GitHubPage>
  );
}
