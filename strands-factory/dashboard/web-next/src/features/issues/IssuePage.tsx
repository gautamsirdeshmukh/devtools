/**
 * /issues/:owner/:repo/:number: one issue. The header (repo, title, state, labels, assignees), the
 * maintainer's own actions (Ask Strandly, assign me, labels, close or reopen, open on GitHub),
 * Strandly's take, then the body, comments and the comment box.
 *
 * Writes are the USER's decisions under the user's token, never AI text. Each write is optimistic:
 * patch local state, call GitHub, and on failure revert and say so; on success refetch quietly.
 */
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  Dialog,
  DialogTrigger,
  Input,
  ListBox,
  ListBoxItem,
  Popover,
  SearchField,
  type Selection,
} from "react-aria-components";
import { IconAlertCircle, IconCheck, IconDots, IconSearch, IconTag, IconUserPlus } from "@tabler/icons-react";
import { useParams } from "react-router-dom";
import { useApi } from "../../api/ApiContext";
import { LabelDot, LabelPills } from "../../components/LabelPill";
import { Markdown } from "../../components/Markdown";
import { NoTokenState } from "../../components/NoTokenState";
import { useGitHub } from "../../github/GitHubContext";
import { relTimeAgo } from "../../lib/format";
import { ROUTES } from "../../lib/links";
import { itemToSessionId } from "../../lib/sessionId";
import { useBack } from "../../lib/useBack";
import type { WorkProduct } from "../../types/workProduct";
import { Button, IconButton, Menu } from "../../ui";
import {
  AskStrandlyButton,
  BackRow,
  CommentBox,
  DetailSkeleton,
  Entry,
  EntryEmpty,
  GitHubPage,
  LinkButton,
  ListMessage,
  Person,
  RefreshButton,
  Tag,
  TakeCard,
  partClasses as parts,
  useAskStrandly,
  useToast,
} from "../pulls/parts";
import { errorText, isMockUnavailable, plural, tokenProblem } from "../pulls/view";
import {
  fetchEarlierComments,
  fetchIssueDetail,
  ISSUE_COMMENTS_PAGE,
  isNotFoundError,
  labelOrder,
  mergeRefreshedDetail,
  setIssueState,
  withEarlierComments,
  type GhLabel,
  type IssueComment,
  type IssueDetail,
} from "./data";
import classes from "./issues.module.css";

function LabelPicker({
  all,
  selected,
  onToggle,
  className,
}: {
  all: GhLabel[];
  selected: GhLabel[];
  onToggle: (label: GhLabel, on: boolean) => void;
  className?: string;
}) {
  const [q, setQ] = useState("");
  // The order is fixed when the picker opens, so a label doesn't jump while it is being toggled.
  const [order, setOrder] = useState<string[]>([]);
  const on = useMemo(() => new Set(selected.map((l) => l.name)), [selected]);
  const byName = useMemo(() => new Map(all.map((l) => [l.name, l])), [all]);
  const shown = useMemo(() => {
    const t = q.trim().toLowerCase();
    const names = order.length ? order : all.map((l) => l.name);
    return names.map((n) => byName.get(n)).filter((l): l is GhLabel => !!l && (!t || l.name.toLowerCase().includes(t)));
  }, [order, all, byName, q]);
  const change = (keys: Selection) => {
    if (keys === "all") return;
    for (const l of shown) {
      const want = keys.has(l.name);
      if (want !== on.has(l.name)) onToggle(l, want);
    }
  };
  return (
    <DialogTrigger
      onOpenChange={(open) => {
        if (!open) return;
        setQ("");
        setOrder(labelOrder(all, selected));
      }}
    >
      <Button variant="secondary" className={className} icon={<IconTag size={15} stroke={1.8} />}>
        Labels{selected.length ? ` · ${selected.length}` : ""}
      </Button>
      <Popover placement="bottom start" className={parts.picker}>
        <Dialog aria-label="Labels" className={parts.pickerDialog}>
          <SearchField aria-label="Filter labels" value={q} onChange={setQ} autoFocus className={parts.pickerFind}>
            <IconSearch size={15} stroke={1.8} aria-hidden />
            <Input placeholder="Filter labels" />
          </SearchField>
          <ListBox
            aria-label="Labels"
            selectionMode="multiple"
            // Escape closes the picker; by default it would clear the selection, removing every label.
            escapeKeyBehavior="none"
            selectedKeys={on}
            onSelectionChange={change}
            className={parts.pickerList}
            renderEmptyState={() => <div className={parts.pickerEmpty}>{all.length ? "No labels match." : "This repository has no labels."}</div>}
          >
            {shown.map((l) => (
              <ListBoxItem key={l.name} id={l.name} textValue={l.name} className={parts.option}>
                <span className={parts.box} aria-hidden>
                  <IconCheck size={12} stroke={3} />
                </span>
                <LabelDot color={l.color} />
                <span>{l.name}</span>
              </ListBoxItem>
            ))}
          </ListBox>
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}

export function IssuePage() {
  const { owner = "", repo: name = "", number: numStr = "" } = useParams();
  const number = /^\d+$/.test(numStr) ? Number(numStr) : NaN;
  const validRoute = !!owner && !!name && Number.isInteger(number) && number > 0;
  const repo = `${owner}/${name}`;
  const goBack = useBack(ROUTES.issues);
  const api = useApi();
  const { client, viewer, validating, tokenError } = useGitHub();
  const [toast, showToast] = useToast();

  const [loaded, setLoaded] = useState<IssueDetail | null>(null);
  // Only a detail for THIS route is rendered or written against: `loaded` can still hold the previous
  // issue for a frame after navigation (the reset in `load` runs post-paint).
  const issue = loaded && loaded.repo === repo && loaded.number === number ? loaded : null;
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [notFound, setNotFound] = useState(false);
  const [unavailable, setUnavailable] = useState(false);
  const reqId = useRef(0);
  // The routed identity as of the latest render: what an async continuation checks it still owns.
  const routeRef = useRef(`${repo}#${number}`);
  routeRef.current = `${repo}#${number}`;
  const shownRef = useRef(false);
  shownRef.current = issue !== null;

  /**
   * @param quiet keep the rendered issue while refetching (after a write or Refresh) instead of
   *   dropping it; @param fresh bypass the GitHub read cache (Refresh).
   */
  const load = useCallback(
    (quiet: boolean, fresh = false) => {
      const id = ++reqId.current;
      if (!quiet) {
        // A new issue (route change): drop the previous one so its body and comments don't show
        // under the new ref while this one loads, and forget any earlier-page load it had in flight.
        setLoaded(null);
        setNotFound(false);
        setLoadingEarlier(false);
      }
      setLoading(true);
      setError(null);
      if (!validRoute) {
        setNotFound(true);
        setLoading(false);
        return;
      }
      if (!client) {
        setLoading(false);
        return;
      }
      fetchIssueDetail(client, owner, name, number, { fresh })
        .then((d) => {
          if (id !== reqId.current) return;
          setUnavailable(false);
          setNotFound(d === null);
          // A quiet refresh re-reads only the newest comments page; keep earlier pages already loaded.
          if (d) setLoaded((prev) => (quiet ? mergeRefreshedDetail(prev, d) : d));
        })
        .catch((e: unknown) => {
          if (id !== reqId.current) return;
          if (isMockUnavailable(e)) return setUnavailable(true);
          // GitHub pairs `issue: null` with an error for a bad number: that's "not found", not a fault.
          if (isNotFoundError(errorText(e))) return setNotFound(true);
          setError(errorText(e));
          if (shownRef.current) showToast(`Couldn't refresh: ${errorText(e)}`, "error");
        })
        .finally(() => id === reqId.current && setLoading(false));
    },
    [client, validRoute, owner, name, number, showToast],
  );
  useEffect(() => {
    if (validating) return;
    load(false);
  }, [load, validating]);

  /** After any write: refetch quietly (newest comments page only; earlier pages stay loaded). */
  const refresh = useCallback(() => load(true), [load]);

  // Strandly's take: optional, never blocks the page.
  const [take, setTake] = useState<WorkProduct | null>(null);
  useEffect(() => {
    let live = true;
    setTake(null);
    if (!validRoute) return;
    api
      .getTriageForSession(itemToSessionId(repo, "issue", number))
      .then((wp) => live && wp && setTake(wp))
      .catch(() => {});
    return () => {
      live = false;
    };
  }, [api, validRoute, number, repo]);

  // "Load N earlier comments": the page before the oldest loaded one (GraphQL `before:` cursor),
  // ISSUE_COMMENTS_PAGE at a time, merged by id INTO THE CURRENT issue. Owned by the issue identity,
  // not the detail request id: a quiet refresh after a write (same issue) must not strand the flag
  // or drop the page; only navigating to another issue does.
  const [loadingEarlier, setLoadingEarlier] = useState(false);
  async function loadEarlier() {
    if (!client || !issue?.earlierCursor || loadingEarlier) return;
    const key = `${issue.repo}#${issue.number}`;
    setLoadingEarlier(true);
    try {
      const page = await fetchEarlierComments(client, owner, name, number, issue.earlierCursor);
      // Stitch into the CURRENT detail of the same issue (a quiet refresh may have replaced it).
      setLoaded((cur) => (cur && `${cur.repo}#${cur.number}` === key ? withEarlierComments(cur, page) : cur));
    } catch (e) {
      if (routeRef.current === key) showToast(`Couldn't load earlier comments: ${errorText(e)}`, "error");
    } finally {
      if (routeRef.current === key) setLoadingEarlier(false);
    }
  }

  const ask = useAskStrandly(repo, "issue", number, issue?.url ?? `https://github.com/${repo}/issues/${number}`);

  // --- Writes (optimistic) ----------------------------------------------------------------------

  const [busy, setBusy] = useState<string | null>(null);

  async function assignMe() {
    if (!client || !viewer || !issue) return;
    if (issue.assignees.some((a) => a.login === viewer.login)) return;
    const prev = issue;
    setLoaded({ ...issue, assignees: [...issue.assignees, { login: viewer.login, avatarUrl: "" }] });
    setBusy("assign");
    try {
      await client.assign(repo, number, [viewer.login]);
      showToast("Assigned to you");
      refresh();
    } catch (e) {
      setLoaded(prev);
      showToast(`Couldn't assign: ${errorText(e)}`, "error");
    } finally {
      setBusy(null);
    }
  }

  async function toggleLabel(label: GhLabel, on: boolean) {
    if (!client || !issue) return;
    const prev = issue;
    setLoaded({
      ...issue,
      labels: on ? [...issue.labels, label] : issue.labels.filter((l) => l.name !== label.name),
    });
    try {
      if (on) await client.addLabels(repo, number, [label.name]);
      else await client.removeLabel(repo, number, label.name);
      refresh();
    } catch (e) {
      setLoaded(prev);
      showToast(`${on ? "Couldn't add" : "Couldn't remove"} ${label.name}: ${errorText(e)}`, "error");
    }
  }

  async function toggleState() {
    if (!client || !issue) return;
    const prev = issue;
    const next = issue.state === "OPEN" ? "closed" : "open";
    setLoaded({ ...issue, state: next === "open" ? "OPEN" : "CLOSED" });
    setBusy("state");
    try {
      await setIssueState(client, repo, number, next);
      showToast(next === "closed" ? "Issue closed" : "Issue reopened");
      refresh();
    } catch (e) {
      setLoaded(prev);
      showToast(`${next === "closed" ? "Couldn't close" : "Couldn't reopen"}: ${errorText(e)}`, "error");
    } finally {
      setBusy(null);
    }
  }

  async function send(body: string) {
    if (!client || !issue) return;
    const prev = issue;
    const local: IssueComment = {
      id: `local-${Date.now()}`,
      author: viewer ? { login: viewer.login, avatarUrl: "" } : null,
      body,
      createdAt: new Date().toISOString(),
      url: issue.url,
    };
    setLoaded({ ...issue, comments: [...issue.comments, local], commentsTotal: issue.commentsTotal + 1 });
    try {
      await client.postComment(repo, number, body);
      refresh();
    } catch (e) {
      setLoaded(prev);
      throw e;
    }
  }

  // --- Render -----------------------------------------------------------------------------------

  const login = viewer?.login ?? null;
  const isOpen = issue?.state !== "CLOSED";
  const assignedToMe = !!viewer && !!issue?.assignees.some((a) => a.login === viewer.login);
  const noAccess = !client || unavailable;
  const notShown = issue ? issue.commentsTotal - issue.comments.length : 0;

  const badToken = !!tokenError && !viewer && !validating;

  let content;
  if (badToken) content = <NoTokenState title="GitHub didn't accept your token" message={tokenProblem(tokenError ?? "")} action="Update your GitHub token" />;
  else if (noAccess) content = <NoTokenState message="Add a GitHub token to read and triage issues." />;
  else if (notFound)
    content = (
      <ListMessage icon={<IconAlertCircle size={26} stroke={1.6} />} title="Issue not found">
        {validRoute ? `${repo}#${number} isn't an issue this token can see.` : "This link doesn't point at an issue."}
      </ListMessage>
    );
  else if (!issue && (loading || validating)) content = <DetailSkeleton label="Loading issue" />;
  else if (!issue)
    content = (
      <ListMessage
        icon={<IconAlertCircle size={26} stroke={1.6} />}
        title="Couldn't load this issue"
        action={
          <Button variant="secondary" onPress={() => load(false, true)}>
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
          <a href={`https://github.com/${issue.repo}`} target="_blank" rel="noopener noreferrer">
            {issue.repo}
          </a>
          <span>#{issue.number}</span>
        </div>
        <h1 className={parts.title}>{issue.title}</h1>
        <div className={parts.meta}>
          <Tag tone={isOpen ? "done" : "plain"}>{isOpen ? "Open" : "Closed"}</Tag>
          <Person login={issue.author?.login} viewer={login} prefix="opened by" />
          <span className={parts.metaQuiet}>{relTimeAgo(issue.createdAt)}</span>
          {issue.commentsTotal ? <span className={parts.metaQuiet}>{plural(issue.commentsTotal, "comment")}</span> : null}
          {issue.milestone ? <span className={parts.metaQuiet}>Milestone {issue.milestone}</span> : null}
        </div>
        {issue.labels.length || issue.assignees.length ? (
          <div className={parts.people}>
            {issue.labels.length ? <LabelPills labels={issue.labels} max={12} /> : <Tag>Untriaged</Tag>}
            {issue.assignees.length ? (
              <span>
                Assigned to{" "}
                {issue.assignees.map((a, i) => (
                  <span key={a.login}>
                    {i ? ", " : ""}
                    <b>{viewer && a.login === viewer.login ? "you" : a.login}</b>
                  </span>
                ))}
              </span>
            ) : null}
          </div>
        ) : null}
        <div className={parts.actions}>
          <AskStrandlyButton variant="primary" onPress={ask} className={parts.actionBtn} />
          <Button
            variant="secondary"
            className={`${parts.actionBtn} ${parts.onlyDesktop}`}
            icon={<IconUserPlus size={15} stroke={1.8} />}
            onPress={() => void assignMe()}
            isDisabled={!viewer || assignedToMe || busy === "assign"}
          >
            {assignedToMe ? "Assigned to you" : "Assign me"}
          </Button>
          <LabelPicker all={issue.repoLabels} selected={issue.labels} onToggle={(l, on) => void toggleLabel(l, on)} className={parts.actionBtn} />
          <Button
            variant="secondary"
            className={`${parts.actionBtn} ${parts.onlyDesktop}`}
            onPress={() => void toggleState()}
            isDisabled={busy === "state"}
          >
            {isOpen ? "Close issue" : "Reopen issue"}
          </Button>
          <LinkButton href={issue.url} className={`${parts.actionBtn} ${parts.onlyDesktop}`}>
            Open on GitHub
          </LinkButton>
          <span className={`${parts.onlyPhone} ${classes.more}`}>
            <Menu
              label="More actions"
              placement="bottom end"
              onAction={(id) => {
                if (id === "assign") void assignMe();
                else if (id === "state") void toggleState();
                else if (id === "github") window.open(issue.url, "_blank", "noopener,noreferrer");
              }}
              items={[
                { id: "assign", label: assignedToMe ? "Assigned to you" : "Assign me", isDisabled: !viewer || assignedToMe },
                { id: "state", label: isOpen ? "Close issue" : "Reopen issue" },
                { id: "github", label: "Open on GitHub" },
              ]}
              trigger={
                <IconButton label="More actions" className={classes.moreBtn}>
                  <IconDots size={18} stroke={1.8} />
                </IconButton>
              }
            />
          </span>
        </div>
        {take ? <TakeCard wp={take} /> : null}
        <div className={parts.thread}>
          <Entry login={issue.author?.login} avatarUrl={issue.author?.avatarUrl} viewer={login} at={issue.createdAt} verb="opened this" url={issue.url}>
            {issue.body.trim() ? <Markdown text={issue.body} /> : <EntryEmpty>No description provided.</EntryEmpty>}
          </Entry>
          {issue.earlierCursor ? (
            <div className={parts.earlier}>
              <Button variant="ghost" size="sm" onPress={() => void loadEarlier()} isDisabled={loadingEarlier}>
                {loadingEarlier ? "Loading…" : `Load ${plural(Math.min(ISSUE_COMMENTS_PAGE, Math.max(1, notShown)), "earlier comment")}`}
              </Button>
              {notShown > 0 ? <span>{notShown} not shown</span> : null}
            </div>
          ) : notShown > 0 ? (
            <div className={parts.earlier}>
              <span>{plural(notShown, "earlier comment")} not shown.</span>
              <a href={issue.url} target="_blank" rel="noopener noreferrer">
                Read them on GitHub
              </a>
            </div>
          ) : null}
          {issue.comments.map((c) => (
            <Entry key={c.id} login={c.author?.login} avatarUrl={c.author?.avatarUrl} viewer={login} at={c.createdAt} url={c.id.startsWith("local-") ? undefined : c.url}>
              <Markdown text={c.body} />
            </Entry>
          ))}
          <CommentBox onSubmit={send} />
        </div>
      </>
    );

  return (
    <GitHubPage resetKey={`${repo}#${number}`}>
      <BackRow label="Issues" onBack={goBack}>
        {issue ? <RefreshButton onPress={() => load(true, true)} busy={loading} /> : null}
      </BackRow>
      {content}
      {toast}
    </GitHubPage>
  );
}
