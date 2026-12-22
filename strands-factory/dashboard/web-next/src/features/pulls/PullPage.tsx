/**
 * /pulls/:owner/:repo/:number: one pull request. The header (repo, branch, title, state, checks,
 * author), the actions (Review, Ask Strandly, Open on GitHub), Strandly's take, then Conversation,
 * Files and Checks tabs (the tab is in `?tab=`). The review sheet posts the user's own review
 * (Approve / Request changes / Comment) with their token; Ask Strandly opens the item's chat.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { IconAlertCircle, IconCheck, IconChecks, IconExternalLink } from "@tabler/icons-react";
import { useParams, useSearchParams } from "react-router-dom";
import { useApi } from "../../api/ApiContext";
import { LabelPills } from "../../components/LabelPill";
import { Markdown } from "../../components/Markdown";
import { NoTokenState } from "../../components/NoTokenState";
import { useGitHub } from "../../github/GitHubContext";
import { relTimeAgo } from "../../lib/format";
import { ROUTES } from "../../lib/links";
import { itemToSessionId } from "../../lib/sessionId";
import { useBack } from "../../lib/useBack";
import type { WorkProduct } from "../../types/workProduct";
import { Button, Segmented, Sheet, Tabs, TextField } from "../../ui";
import { ChecksTag, DecisionTag, MergeableTag, ReviewStateTag, StateTag } from "./badges";
import {
  fetchEarlierPages,
  fetchPullDetail,
  hasEarlier,
  mergeRefreshedConversation,
  notLoadedCount,
  postLineComment,
  submitReview,
  withConversation,
  withEarlierConversation,
  type PullDetail,
  type ReviewEvent,
} from "./data";
import { splitPath } from "./diff";
import { FilesTab, useFilesState } from "./FilesTab";
import {
  AskStrandlyButton,
  BackRow,
  CommentBox,
  DetailSkeleton,
  DiffStat,
  Entry,
  EntryEmpty,
  GitHubPage,
  ListCard,
  ListMessage,
  Person,
  RefreshButton,
  StillMark,
  TakeCard,
  TextButton,
  partClasses as parts,
  useAskStrandly,
  notify,
} from "./parts";
import { useIsPhone } from "../../lib/useIsPhone";
import {
  checkSummaryText,
  checkTone,
  checkWord,
  errorText,
  isMockUnavailable,
  isNotFoundError,
  plural,
  reviewerGroups,
  sortChecks,
  summarizeChecks,
  tokenProblem,
  visibleFindings,
} from "./view";
import classes from "./Pull.module.css";

type Tab = "conversation" | "files" | "checks";
const TABS: Tab[] = ["conversation", "files", "checks"];
/** Passed checks shown before "Show N more passed". */
const PASSED_SHOWN = 5;

function useTab(): [Tab, (t: Tab) => void] {
  const [params, setParams] = useSearchParams();
  const raw = params.get("tab");
  const tab: Tab = (TABS as string[]).includes(raw ?? "") ? (raw as Tab) : "conversation";
  const set = useCallback(
    (t: Tab) => {
      const next = new URLSearchParams(params);
      if (t === "conversation") next.delete("tab");
      else next.set("tab", t);
      setParams(next, { replace: true });
    },
    [params, setParams],
  );
  return [tab, set];
}

/** The newest draft review Strandly wrote for this PR, or null. Optional: never blocks the page. */
function useReview(repo: string, number: number, enabled: boolean): WorkProduct | null {
  const api = useApi();
  const [wp, setWp] = useState<WorkProduct | null>(null);
  useEffect(() => {
    let live = true;
    setWp(null);
    if (!enabled) return;
    api
      .getReviewForSession(itemToSessionId(repo, "pr", number))
      .then((r) => live && setWp(r))
      .catch(() => {
        // the take card is optional; the page reads fine without it
      });
    return () => {
      live = false;
    };
  }, [api, repo, number, enabled]);
  return wp;
}

function ConversationTab({
  pr,
  viewer,
  canWrite,
  draft,
  setDraft,
  onComment,
  onLoadEarlier,
  loadingEarlier,
}: {
  pr: PullDetail;
  viewer: string | null;
  canWrite: boolean;
  draft: string;
  setDraft: (v: string) => void;
  onComment: (body: string) => Promise<void>;
  onLoadEarlier: () => void;
  loadingEarlier: boolean;
}) {
  const notLoaded = notLoadedCount(pr.conversation);
  return (
    <div className={parts.thread}>
      <Entry login={pr.author?.login} avatarUrl={pr.author?.avatarUrl} viewer={viewer} at={pr.createdAt} verb="opened this" url={pr.url}>
        {pr.body.trim() ? <Markdown text={pr.body} /> : <EntryEmpty>No description.</EntryEmpty>}
      </Entry>
      {hasEarlier(pr.conversation) ? (
        // The newest PULL_CONVERSATION_PAGE comments and reviews are loaded; this walks `before:`
        // cursors one page at a time (README "Pagination & limits").
        <div className={parts.earlier}>
          <Button variant="ghost" size="sm" onPress={onLoadEarlier} isDisabled={loadingEarlier}>
            {loadingEarlier ? "Loading…" : "Load earlier comments"}
          </Button>
          {notLoaded > 0 ? <span>{notLoaded} not shown</span> : null}
        </div>
      ) : null}
      {pr.timeline.map((t) => (
        <Entry
          key={t.id}
          login={t.author?.login}
          avatarUrl={t.author?.avatarUrl}
          viewer={viewer}
          at={t.at}
          url={t.url}
          tag={t.kind === "review" && t.state ? <ReviewStateTag state={t.state} /> : null}
        >
          {t.body.trim() ? (
            <Markdown text={t.body} />
          ) : (
            <EntryEmpty>{t.state === "APPROVED" ? "Approved these changes." : "Reviewed without a comment."}</EntryEmpty>
          )}
        </Entry>
      ))}
      <CommentBox
        value={draft}
        onChange={setDraft}
        onSubmit={onComment}
        disabled={!canWrite}
        placeholder={canWrite ? "Write a comment" : "Add a GitHub token to comment"}
      />
    </div>
  );
}

function ChecksTab({ pr }: { pr: PullDetail }) {
  const [all, setAll] = useState(false);
  const summary = summarizeChecks(pr.checks);
  const sorted = useMemo(() => sortChecks(pr.checks), [pr.checks]);
  const firstPassed = sorted.findIndex((c) => checkTone(c.status) === "done");
  const cut = firstPassed < 0 ? sorted.length : firstPassed + PASSED_SHOWN;
  const shown = all ? sorted : sorted.slice(0, cut);
  const hidden = sorted.length - shown.length;
  if (!pr.checks.length)
    return (
      <ListMessage icon={<IconChecks size={26} stroke={1.6} />} title="No checks reported">
        GitHub has no status checks for the latest commit.
      </ListMessage>
    );
  return (
    <div>
      <div className={classes.checksHead}>
        <b>{plural(summary.total, "check")}</b>
        <span>{checkSummaryText(summary)}</span>
        {pr.mergeable === "CONFLICTING" ? <MergeableTag mergeable={pr.mergeable} /> : null}
        {pr.mergeable === "UNKNOWN" ? <span>GitHub is still checking whether it merges cleanly.</span> : null}
      </div>
      <ListCard>
        {shown.map((c, i) => (
          <div key={`${c.name}-${i}`} className={classes.check}>
            <StillMark status={checkTone(c.status)} label={checkWord(c.status)} />
            <span className={classes.checkName}>{c.name}</span>
            <span className={classes.checkWord}>{checkWord(c.status)}</span>
            {c.url ? (
              <a href={c.url} target="_blank" rel="noopener noreferrer" className={classes.checkLink} aria-label={`Open ${c.name} on GitHub`}>
                <IconExternalLink size={15} stroke={1.8} />
              </a>
            ) : (
              <span />
            )}
          </div>
        ))}
        {hidden > 0 ? (
          <Button variant="ghost" className={classes.moreChecks} onPress={() => setAll(true)}>
            Show {hidden} more passed
          </Button>
        ) : null}
      </ListCard>
    </div>
  );
}

const EVENT_LABEL: Record<ReviewEvent, string> = { APPROVE: "Approve", REQUEST_CHANGES: "Request changes", COMMENT: "Comment" };

function ReviewSheet({
  isOpen,
  onOpenChange,
  onSubmit,
}: {
  isOpen: boolean;
  onOpenChange: (open: boolean) => void;
  onSubmit: (event: ReviewEvent, body: string) => Promise<void>;
}) {
  const [event, setEvent] = useState<ReviewEvent>("COMMENT");
  const [body, setBody] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const needsBody = event !== "APPROVE";
  useEffect(() => {
    if (isOpen) setError(null);
  }, [isOpen]);
  const submit = async () => {
    setBusy(true);
    setError(null);
    try {
      await onSubmit(event, body.trim());
      setBody("");
      setEvent("COMMENT");
      onOpenChange(false);
    } catch (e) {
      setError(errorText(e));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Sheet isOpen={isOpen} onOpenChange={onOpenChange} title="Your review">
      <div className={classes.sheetBody}>
        <div className={classes.fullSeg}>
          <Segmented<ReviewEvent>
            fullWidth
            label="Review type"
            value={event}
            onChange={setEvent}
            options={(Object.keys(EVENT_LABEL) as ReviewEvent[]).map((v) => ({ value: v, label: EVENT_LABEL[v] }))}
          />
        </div>
        <TextField
          multiline
          autoFocus
          label={event === "APPROVE" ? "Note (optional)" : event === "REQUEST_CHANGES" ? "What should change" : "Comment"}
          placeholder={event === "APPROVE" ? "Anything to add?" : event === "REQUEST_CHANGES" ? "Say what needs to change" : "Leave a review comment"}
          value={body}
          onChange={setBody}
        />
        <p className={classes.sheetNote}>Posts to GitHub as you.</p>
        {error ? (
          <p className={classes.sheetError} role="alert">
            {error}
          </p>
        ) : null}
        <div className={classes.sheetActions}>
          <Button variant="ghost" onPress={() => onOpenChange(false)}>
            Cancel
          </Button>
          <Button variant="primary" isDisabled={busy || (needsBody && !body.trim())} onPress={() => void submit()}>
            {busy ? "Posting…" : event === "COMMENT" ? "Post comment" : EVENT_LABEL[event]}
          </Button>
        </div>
      </div>
    </Sheet>
  );
}

export function PullPage() {
  const { owner = "", repo: name = "", number: numStr = "" } = useParams();
  const number = /^\d+$/.test(numStr) ? Number(numStr) : NaN;
  const validRoute = !!owner && !!name && Number.isInteger(number) && number > 0;
  const repo = `${owner}/${name}`;
  const { client, viewer, validating, tokenError } = useGitHub();
  const [tab, setTab] = useTab();
  const goBack = useBack(ROUTES.pulls);
  const isPhone = useIsPhone();

  const [loaded, setLoaded] = useState<PullDetail | null>(null);
  // Only a detail for THIS route is ever rendered or written against. `loaded` may still hold the
  // previous PR for a frame after navigation (its reset below runs post-paint); without this gate
  // that frame shows PR 1's body with live controls whose requests target PR 2.
  const pr = loaded && loaded.repo === repo && loaded.number === number ? loaded : null;
  // The routed identity as of the latest render: what an async continuation checks it still owns.
  const routeKey = `${repo}#${number}`;
  const routeRef = useRef(routeKey);
  routeRef.current = routeKey;
  const shownRef = useRef(false);
  shownRef.current = pr !== null;
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);
  const [unavailable, setUnavailable] = useState(false);
  const [reviewOpen, setReviewOpen] = useState(false);
  const [loadingEarlier, setLoadingEarlier] = useState(false);
  const [draft, setDraft] = useState("");
  // The Files tab fetches once it has been opened, then keeps its state across tab switches.
  const [filesVisited, setFilesVisited] = useState(tab === "files");
  useEffect(() => {
    if (tab === "files") setFilesVisited(true);
  }, [tab]);

  // Route identity changed: drop the old PR and every bit of per-PR UI state.
  useEffect(() => {
    setLoaded((prev) => (prev && prev.repo === repo && prev.number === number ? prev : null));
    setReviewOpen(false);
    setLoadingEarlier(false);
    setError(null);
    setDraft("");
  }, [repo, number]);

  // Latest request wins: a result for a superseded load (route change, or a reload that overtook
  // it) is dropped. `fresh` bypasses the GitHub read cache (Refresh); a reload after a write doesn't
  // need it, because the write already cleared the cache.
  const reqId = useRef(0);
  const load = useCallback(
    (fresh: boolean) => {
      if (!client || !validRoute) {
        setLoading(false);
        return;
      }
      const id = ++reqId.current;
      setLoading(true);
      setError(null);
      fetchPullDetail(client, repo, number, { fresh })
        // A reload after a write re-reads only the newest comments and reviews page: keep the
        // earlier pages the user already loaded (same PR only; a route change starts clean).
        .then((d) => {
          if (id !== reqId.current) return;
          setUnavailable(false);
          setLoaded((prev) =>
            prev && prev.repo === d.repo && prev.number === d.number
              ? withConversation(d, mergeRefreshedConversation(prev.conversation, d.conversation))
              : d,
          );
        })
        .catch((e) => {
          if (id !== reqId.current) return;
          if (isMockUnavailable(e)) return setUnavailable(true);
          setError(errorText(e));
          // A refresh that fails while the PR is on screen keeps it there and says so.
          if (shownRef.current) notify(`Couldn't refresh: ${errorText(e)}`, "error");
        })
        .finally(() => id === reqId.current && setLoading(false));
    },
    [client, validRoute, repo, number],
  );
  useEffect(() => {
    if (validating) return;
    load(false);
    return () => {
      reqId.current++;
    };
  }, [load, validating]);
  const reload = useCallback(() => load(false), [load]);

  const review = useReview(repo, number, validRoute);
  const findings = useMemo(() => visibleFindings(review?.findings), [review]);
  const files = useFilesState(client, repo, number, pr?.headOid ?? null, filesVisited && pr !== null);
  const ask = useAskStrandly(repo, "pr", number, pr?.url ?? `https://github.com/${repo}/pull/${number}`);

  // Writes need a client AND the rendered PR to be the routed one (see `pr` above).
  const canWrite = !!client && pr !== null;
  const isOpen = !!pr && pr.state !== "merged" && pr.state !== "closed";
  const login = viewer?.login ?? null;

  // "Load earlier": the page(s) before the oldest loaded comment and review, merged by id INTO THE
  // CURRENT conversation (a reload after a write may have landed meanwhile). A result for a PR the
  // user has navigated away from is dropped.
  const onLoadEarlier = useCallback(async () => {
    if (!client || !pr || !hasEarlier(pr.conversation) || loadingEarlier) return;
    const key = `${pr.repo}#${pr.number}`;
    setLoadingEarlier(true);
    try {
      const page = await fetchEarlierPages(client, pr.repo, pr.number, pr.conversation);
      setLoaded((cur) =>
        cur && `${cur.repo}#${cur.number}` === key ? withConversation(cur, withEarlierConversation(cur.conversation, page)) : cur,
      );
    } catch (e) {
      if (routeRef.current === key) notify(`Couldn't load earlier comments: ${errorText(e)}`, "error");
    } finally {
      // Owned by this PR only: after navigating away the identity effect already reset the flag.
      if (routeRef.current === key) setLoadingEarlier(false);
    }
  }, [client, pr, loadingEarlier]);

  const onComment = useCallback(
    async (body: string) => {
      if (!client || !pr) return;
      await client.postComment(pr.repo, pr.number, body);
      notify("Comment posted");
      reload();
    },
    [client, pr, reload],
  );

  const onReview = useCallback(
    async (event: ReviewEvent, body: string) => {
      if (!client || !pr) return;
      await submitReview(client, pr.repo, pr.number, event, body);
      notify(event === "APPROVE" ? "Approved" : event === "REQUEST_CHANGES" ? "Changes requested" : "Review posted");
      reload();
    },
    [client, pr, reload],
  );

  const headOid = pr?.headOid ?? null;
  const onLineComment = useMemo(
    () =>
      client && canWrite && headOid
        ? async (path: string, line: number, side: "LEFT" | "RIGHT", body: string) => {
            await postLineComment(client, repo, number, { body, commitId: headOid, path, line, side });
            notify(`Comment posted on ${splitPath(path).base}, line ${line}`);
          }
        : undefined,
    [canWrite, client, headOid, repo, number],
  );

  const noAccess = !client || unavailable;

  const badToken = !!tokenError && !viewer && !validating;

  let content;
  if (badToken) content = <NoTokenState title="GitHub didn't accept your token" message={tokenProblem(tokenError ?? "")} action="Update your GitHub token" />;
  else if (noAccess) content = <NoTokenState message="Add a GitHub token to read and review pull requests." />;
  else if (!validRoute)
    content = <ListMessage icon={<IconAlertCircle size={26} stroke={1.6} />} title="This isn't a pull request we can open" />;
  else if (!pr && (loading || validating)) content = <DetailSkeleton label="Loading pull request" />;
  else if (!pr && error && isNotFoundError(error))
    content = (
      <ListMessage icon={<IconAlertCircle size={26} stroke={1.6} />} title="Pull request not found">
        {`${repo}#${number} isn't a pull request this token can see.`}
      </ListMessage>
    );
  else if (!pr)
    content = (
      <ListMessage
        icon={<IconAlertCircle size={26} stroke={1.6} />}
        title="Couldn't load this pull request"
        action={
          <Button variant="secondary" onPress={() => load(true)}>
            Try again
          </Button>
        }
      >
        {error}
      </ListMessage>
    );
  else
    content = (
      <>
        <div className={parts.ref}>
          <a href={`https://github.com/${pr.repo}`} target="_blank" rel="noopener noreferrer">
            {pr.repo}
          </a>
          <span>#{pr.number}</span>
          <span className={parts.branch}>
            {pr.headRefName} → {pr.baseRefName}
          </span>
        </div>
        <h1 className={parts.title}>{pr.title}</h1>
        <div className={parts.meta}>
          {pr.state === "open" ? null : <StateTag state={pr.state} />}
          <DecisionTag decision={pr.reviewDecision} />
          <ChecksTag ci={pr.ciState} />
          <MergeableTag mergeable={pr.mergeable} />
          <Person login={pr.author?.login} viewer={login} />
          <DiffStat additions={pr.additions} deletions={pr.deletions} />
          <span className={parts.metaQuiet}>updated {relTimeAgo(pr.updatedAt)}</span>
        </div>
        {pr.labels.length || pr.reviewers.length || pr.teamRequests.length ? (
          <div className={parts.people}>
            {pr.labels.length ? <LabelPills labels={pr.labels} max={8} /> : null}
            {reviewerGroups(pr.reviewers, pr.teamRequests, login).map((g) => (
              <span key={g.label}>
                {g.label} <b>{g.names.join(", ")}</b>
              </span>
            ))}
          </div>
        ) : null}
        <div className={`${parts.actions} ${isOpen ? "" : parts.actionsTwo}`}>
          {isOpen ? (
            <Button
              variant="primary"
              className={parts.actionBtn}
              icon={<IconCheck size={15} stroke={2.2} />}
              onPress={() => setReviewOpen(true)}
              isDisabled={!canWrite}
            >
              Review
            </Button>
          ) : null}
          <AskStrandlyButton onPress={ask} className={parts.actionBtn} />
          <Button href={pr.url} className={`${parts.actionBtn} ${parts.onlyDesktop}`} icon={<IconExternalLink size={15} stroke={1.8} aria-hidden />}>
            Open on GitHub
          </Button>
          <Button
            href={pr.url}
            aria-label="Open on GitHub"
            className={`${parts.actionBtn} ${parts.onlyPhone}`}
            icon={<IconExternalLink size={16} stroke={1.8} aria-hidden />}
          />
        </div>
        {review ? (
          <TakeCard wp={review}>
            {findings.length ? (
              <TextButton onPress={() => setTab("files")}>See {plural(findings.length, "finding")} in Files</TextButton>
            ) : null}
          </TakeCard>
        ) : null}
        <div className={parts.tabsWrap}>
        <Tabs
          label="Pull request"
          selected={tab}
          onChange={(t) => setTab(t as Tab)}
          tabs={[
            {
              id: "conversation",
              label: (
                <>
                  Conversation<span className={parts.tabCount}>{pr.timeline.length + notLoadedCount(pr.conversation)}</span>
                </>
              ),
              content: (
                <ConversationTab
                  pr={pr}
                  viewer={login}
                  canWrite={canWrite}
                  draft={draft}
                  setDraft={setDraft}
                  onComment={onComment}
                  onLoadEarlier={() => void onLoadEarlier()}
                  loadingEarlier={loadingEarlier}
                />
              ),
            },
            {
              id: "files",
              label: (
                <>
                  Files<span className={parts.tabCount}>{pr.changedFiles}</span>
                </>
              ),
              content: <FilesTab state={files} isPhone={isPhone} findings={findings} onLineComment={onLineComment} />,
            },
            {
              id: "checks",
              label: (
                <>
                  Checks<span className={parts.tabCount}>{pr.checks.length}</span>
                </>
              ),
              content: <ChecksTab pr={pr} />,
            },
          ]}
        />
        </div>
      </>
    );

  return (
    <GitHubPage resetKey={routeKey}>
      <BackRow label="Pull requests" onBack={goBack}>
        {pr ? <RefreshButton onPress={() => load(true)} busy={loading} /> : null}
      </BackRow>
      {content}
      <ReviewSheet isOpen={reviewOpen} onOpenChange={setReviewOpen} onSubmit={onReview} />
    </GitHubPage>
  );
}

