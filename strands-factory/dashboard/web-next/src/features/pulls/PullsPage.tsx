/**
 * /pulls: open pull requests across the scope orgs, newest-updated first. The filter chips (All /
 * Mine / Review requested / Strandly / Involved / Mentioned) and the search text feed one GitHub
 * search; the repository picker narrows the loaded rows. Cursor-paged with Load more. The filter
 * persists in sessionStorage. First pages come from the GitHub read cache (10 minutes), so coming
 * back is instant; Refresh bypasses it.
 */
import { useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { IconAlertCircle, IconGitPullRequest } from "@tabler/icons-react";
import { Link } from "react-router-dom";
import { FilterChips } from "../../components/FilterChips";
import { LabelPill } from "../../components/LabelPill";
import { NoTokenState } from "../../components/NoTokenState";
import { useGitHub } from "../../github/GitHubContext";
import { relTime } from "../../lib/format";
import { pullLink } from "../../lib/links";
import { getScope, subscribeScope } from "../../lib/scope";
import { Button } from "../../ui";
import { repoChipLabel } from "../issues/data";
import {
  appendRows,
  buildSearchQuery,
  effectiveFilter,
  fetchPulls,
  isPullFilter,
  PULL_FILTERS,
  repoChips,
  type PullFilter,
  type PullRow,
} from "./data";
import {
  DiffStat,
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
  SpecTag,
  StillMark,
  partClasses as classes,
  useDebounced,
} from "./parts";
import { ciMark, errorText, isMockUnavailable, plural, pullRowTag, tokenProblem } from "./view";

const FILTER_KEY = "pulls.filter";

const EMPTY_TEXT: Record<PullFilter, string> = {
  all: "Nothing is open in your orgs right now.",
  mine: "You have no open pull requests.",
  "review-requested": "Nobody is waiting on your review.",
  strandly: "Strandly has no open pull requests.",
  involved: "Nothing open involves you.",
  mentioned: "Nothing open mentions you.",
};

function readFilter(): PullFilter | null {
  try {
    const v = sessionStorage.getItem(FILTER_KEY);
    return isPullFilter(v) ? v : null;
  } catch {
    return null;
  }
}
function writeFilter(f: PullFilter) {
  try {
    sessionStorage.setItem(FILTER_KEY, f);
  } catch {
    // storage unavailable: the choice just doesn't persist
  }
}

function PullRowItem({ row, viewer, repoLabel }: { row: PullRow; viewer: string | null; repoLabel: string }) {
  const tag = pullRowTag(row);
  const mark = ciMark(row.ci);
  return (
    <Link to={pullLink(row.repo, row.number)} className={classes.row}>
      <span className={classes.rowMark}>
        <StillMark status={mark.status} label={mark.label} />
      </span>
      <span style={{ minWidth: 0 }}>
        <span className={classes.rowTitle}>{row.title}</span>
        <span className={classes.rowMeta}>
          <span className={classes.nowrap}>
            {repoLabel} #{row.number}
          </span>
          <Person login={row.author?.login} viewer={viewer} />
          <DiffStat additions={row.additions} deletions={row.deletions} />
          {row.comments > 0 ? <span className={classes.nowrap}>{plural(row.comments, "comment")}</span> : null}
          {row.labels.slice(0, 3).map((l) => (
            <span key={l.name} className={classes.rowLabel}>
              <LabelPill label={l} />
            </span>
          ))}
          <SpecTag spec={tag} className={classes.metaTag} />
        </span>
      </span>
      <span className={classes.rowEnd}>
        <span title={new Date(row.updatedAt).toLocaleString()}>{relTime(row.updatedAt)}</span>
        <SpecTag spec={tag} />
      </span>
    </Link>
  );
}

export function PullsPage() {
  const { client, viewer, validating, tokenError } = useGitHub();
  const { orgs } = useSyncExternalStore(subscribeScope, getScope, getScope);

  const [picked, setPicked] = useState<PullFilter | null>(readFilter);
  const filter = effectiveFilter(picked, !!viewer);
  const [text, setText] = useState("");
  const query = useDebounced(text, 350).trim();
  const [repo, setRepo] = useState<string | null>(null);

  const [rows, setRows] = useState<PullRow[]>([]);
  const [total, setTotal] = useState(0);
  const [cursor, setCursor] = useState<string | null>(null);
  const [hasNext, setHasNext] = useState(false);
  const [loading, setLoading] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [more, setMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The demo client answers every read with "no data": that is the no-token state, not a failure.
  const [unavailable, setUnavailable] = useState(false);

  const login = viewer?.login ?? null;
  const q = useMemo(() => buildSearchQuery(orgs, filter, login, query), [orgs, filter, login, query]);
  const gen = useRef(0);
  // Whether the first page on screen was fetched fresh: its cursor pages must be too, or a cached
  // page 2 from minutes ago would be stitched under a just-refreshed page 1.
  const freshPages = useRef(false);

  // First page. `fresh` (Refresh) bypasses the read cache and keeps the current rows on screen
  // while it loads; a query change shows the loading rows.
  const load = useCallback(
    (fresh: boolean) => {
      if (!client) return;
      const my = ++gen.current;
      freshPages.current = fresh;
      if (fresh) setRefreshing(true);
      else setLoading(true);
      setError(null);
      // A page request from the previous query may still be in flight; its generation-guarded
      // cleanup will never run for us, so reset paging state here.
      setMore(false);
      setCursor(null);
      setHasNext(false);
      fetchPulls(client, q, null, { fresh })
        .then((p) => {
          if (my !== gen.current) return;
          setUnavailable(false);
          setRows(p.rows);
          // A repo picked before the query changed may no longer be in the results: don't strand the
          // user on an empty list.
          setRepo((r) => (r && p.rows.some((x) => x.repo === r) ? r : null));
          setTotal(p.total);
          setCursor(p.endCursor);
          setHasNext(p.hasNextPage);
        })
        .catch((e) => {
          if (my !== gen.current) return;
          if (isMockUnavailable(e)) setUnavailable(true);
          else setError(errorText(e));
        })
        .finally(() => {
          if (my !== gen.current) return;
          setLoading(false);
          setRefreshing(false);
        });
    },
    [client, q],
  );

  useEffect(() => {
    if (!client || validating) return;
    load(false);
  }, [client, validating, load]);

  const loadMore = useCallback(() => {
    if (!client || !cursor || more) return;
    const my = gen.current;
    setMore(true);
    fetchPulls(client, q, cursor, { fresh: freshPages.current })
      .then((p) => {
        if (my !== gen.current) return;
        setRows((prev) => appendRows(prev, p.rows));
        setCursor(p.endCursor);
        setHasNext(p.hasNextPage);
      })
      .catch((e) => my === gen.current && setError(errorText(e)))
      .finally(() => my === gen.current && setMore(false));
  }, [client, cursor, more, q]);

  const chips = useMemo(() => repoChips(rows), [rows]);
  const repoOptions = useMemo(() => chips.map((c) => ({ repo: c.repo, label: repoChipLabel(c.repo, chips), count: c.count })), [chips]);
  const visible = useMemo(() => (repo ? rows.filter((r) => r.repo === repo) : rows), [rows, repo]);

  const pick = (f: PullFilter) => {
    setPicked(f);
    writeFilter(f);
    setRepo(null);
  };

  const noAccess = !client || unavailable;
  const badToken = !!tokenError && !viewer && !validating;
  const busy = loading || validating;

  let body;
  if (busy) body = <ListSkeleton label="Loading pull requests" />;
  else if (error && rows.length === 0)
    body = (
      <ListMessage
        icon={<IconAlertCircle size={26} stroke={1.6} />}
        title="Couldn't load pull requests"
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
        icon={<IconGitPullRequest size={26} stroke={1.6} />}
        title="No open pull requests"
        action={
          query ? (
            <Button variant="secondary" onPress={() => setText("")}>
              Clear search
            </Button>
          ) : undefined
        }
      >
        {query ? `Nothing open matches “${query}”.` : EMPTY_TEXT[filter]}
      </ListMessage>
    );
  else
    body = (
      <ListCard>
        {visible.map((r) => (
          <PullRowItem key={`${r.repo}#${r.number}`} row={r} viewer={login} repoLabel={repoChipLabel(r.repo, chips)} />
        ))}
      </ListCard>
    );

  return (
    <GitHubPage>
      <SectionHeader
        section="pulls"
        end={noAccess || badToken ? null : <RefreshButton onPress={() => load(true)} busy={refreshing} isDisabled={busy} />}
      />
      {badToken ? (
        <NoTokenState title="GitHub didn't accept your token" message={tokenProblem(tokenError ?? "")} action="Update your GitHub token" />
      ) : noAccess ? (
        <NoTokenState message="Add a GitHub token to see and review the open pull requests in your orgs." />
      ) : (
        <>
          <SearchBar
            label="Search pull requests"
            placeholder="Search pull requests"
            value={text}
            onChange={setText}
            repos={repoOptions}
            repo={repo}
            onRepo={setRepo}
          />
          <FilterSlot>
            <FilterChips<PullFilter>
              value={filter}
              onChange={pick}
              ariaLabel="Filter pull requests"
              options={PULL_FILTERS.map((f) => {
                const disabled = f.needsViewer && !viewer;
                return { value: f.key, label: f.label, disabled, title: disabled ? "Add a GitHub token to use this filter" : undefined };
              })}
            />
          </FilterSlot>
          {body}
          {!busy && visible.length > 0 ? (
            <ListFoot>
              <span>
                {repo ? `${plural(visible.length, "pull request")} in this repository · ` : ""}
                Showing {rows.length} of {total}
              </span>
              {error ? <span role="alert">{error}</span> : null}
              {hasNext && !repo ? (
                <Button variant="ghost" onPress={loadMore} isDisabled={more}>
                  {more ? "Loading…" : "Load more"}
                </Button>
              ) : null}
              {hasNext && repo ? <span>The repository filter covers loaded results. Clear it to load more.</span> : null}
            </ListFoot>
          ) : null}
        </>
      )}
    </GitHubPage>
  );
}
