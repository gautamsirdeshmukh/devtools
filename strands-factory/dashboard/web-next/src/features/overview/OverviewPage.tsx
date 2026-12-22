/**
 * Overview, the portal's home: a greeting and one-line summary, a composer, then what needs you
 * (each card with the buttons that handle it) beside a rail of what Strandly is working on and
 * what it finished today. The Needs-you heading is a filter menu: a reason swaps the cards for
 * every open item with that reason (`?filter=`). On phones a switch shows one section (`?section=`).
 */
import { useId, type ReactNode } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { IconAlertCircle, IconBrandGithub, IconChevronRight } from "@tabler/icons-react";
import { useUser } from "../../auth/auth";
import { useAuth } from "../../auth/AuthContext";
import { settingsPath } from "../settings/sections";
import { ROUTES } from "../../lib/links";
import { Button, Frog, Segmented } from "../../ui";
import { DoneList, DoneSkeleton, WorkCard, WorkSkeleton } from "./Rail";
import { bucketSearchUrl, filterLabel, filterRows, parseFilter, type Filter, type Reason } from "./buckets";
import { Composer } from "./Composer";
import { FilterHeading } from "./FilterHeading";
import { firstName, greeting, nameFromEmail, summarySentence } from "./data";
import { NeedCard, NeedCardSkeleton } from "./NeedCard";
import { ReasonList, ReasonSkeleton } from "./ReasonList";
import { parseSection, railRows, withParam, type Section } from "./sections";
import { useBuckets, type BucketsModel } from "./useBuckets";
import { useOverview, type GitHubState } from "./useOverview";
import classes from "./Overview.module.css";

function RailSection({ title, count, end, className, children }: { title: string; count?: number; end?: ReactNode; className: string; children: ReactNode }) {
  const id = useId();
  return (
    <section className={className} aria-labelledby={id}>
      <div className={classes.railHead}>
        <h2 id={id} className={classes.railTitle}>
          {title}
          {count === undefined ? null : <span className={classes.railCount}>{count}</span>}
        </h2>
        {end}
      </div>
      {children}
    </section>
  );
}

function Problem({ children, onRetry }: { children: ReactNode; onRetry?: () => void }) {
  return (
    <div className={classes.problem} role="alert">
      <IconAlertCircle size={16} stroke={1.8} aria-hidden />
      <span>{children}</span>
      {onRetry ? (
        <Button variant="ghost" size="sm" onPress={onRetry} className={classes.problemRetry}>
          Retry
        </Button>
      ) : null}
    </div>
  );
}

function GitHubNote({ github, onRetry }: { github: GitHubState; onRetry: () => void }) {
  if (github.status === "no-token") {
    return (
      <Link to={settingsPath("github")} className={classes.note}>
        <IconBrandGithub size={16} stroke={1.7} aria-hidden />
        <span>Add a GitHub token in Settings to see review requests and mentions</span>
      </Link>
    );
  }
  if (github.status === "error") return <Problem onRetry={onRetry}>Couldn't load review requests and mentions from GitHub.</Problem>;
  return null;
}

function ReasonBody({ reason, buckets }: { reason: Reason; buckets: BucketsModel }) {
  const { state } = buckets;
  return state.status === "ready" ? (
        <ReasonList
          reason={reason}
          rows={filterRows(state.rows, reason)}
          total={state.counts[reason]}
          viewer={buckets.login}
          moreHref={bucketSearchUrl(reason, buckets.login ?? "", buckets.orgs)}
        />
  ) : state.status === "error" ? (
    <Problem onRetry={buckets.retry}>Couldn't load your issues and pull requests from GitHub.</Problem>
  ) : (
    <ReasonSkeleton />
  );
}

export function OverviewPage() {
  const user = useUser();
  const o = useOverview();
  const buckets = useBuckets();
  const [params, setParams] = useSearchParams();
  // Without a token there is nothing to filter: the page is what needs you.
  const filters = buckets.state.status !== "no-token";
  const filter = filters ? parseFilter(params.get("filter")) : "all";
  const pick = (f: Filter) => setParams(withParam(params, "filter", f, "all"), { replace: true });
  const section = parseSection(params.get("section"));
  const show = (next: Section) => setParams(withParam(params, "section", next, "needs"), { replace: true });
  const { identity } = useAuth();
  const name = firstName(user) ?? nameFromEmail(identity?.email);
  const date = new Date(o.now);
  const loadingNeeds = !o.ready || o.github.status === "loading";
  const failed = !o.ready && !!o.sessionsError;
  const counts: Partial<Record<Filter, number>> = {
    ...(buckets.state.status === "ready" ? buckets.state.counts : {}),
    ...(loadingNeeds || failed ? {} : { all: o.needs.length }),
  };
  const rail = railRows(o.activity);
  const ready = o.ready && !failed;
  const segment = (label: string, n: number | undefined, needs = false) => (
    <span className={classes.segment}>
      {label}
      {n === undefined ? null : <span className={needs ? classes.segmentNeeds : classes.segmentCount}>{n}</span>}
    </span>
  );

  return (
    <div className={classes.page}>
      <div className={classes.inner}>
        <header className={classes.header}>
          <div className={classes.date}>{date.toLocaleDateString(undefined, { weekday: "long", month: "long", day: "numeric" })}</div>
          <h1 className={classes.greeting}>
            {greeting(date.getHours())}
            {name ? `, ${name}` : ""}
          </h1>
          <p className={classes.lede}>
            {failed ? "Strandly can't load your work right now." : loadingNeeds ? <span className={classes.ledeBone} /> : summarySentence(o.needs.length, o.activity.working.length)}
          </p>
        </header>

        <Composer login={o.login} />

        <Segmented
          label="Show"
          fullWidth
          className={classes.switch}
          value={section}
          onChange={show}
          options={[
            { value: "needs", label: segment(filterLabel(filter), counts[filter], true) },
            { value: "working", label: segment("Working", ready ? o.activity.working.length : undefined) },
            { value: "done", label: segment("Done", ready ? o.activity.done.length : undefined) },
          ]}
        />

        <div className={classes.cols} data-section={section}>
          <section className={classes.main} aria-label={filterLabel(filter)}>
            <FilterHeading value={filter} counts={counts} onChange={filters ? pick : undefined} />
            {filter !== "all" ? (
              <ReasonBody reason={filter} buckets={buckets} />
            ) : (
              <>
                {failed ? (
                  <Problem onRetry={o.retry}>Couldn't load what needs you.</Problem>
                ) : loadingNeeds ? (
                  <div aria-busy="true" aria-label="Loading what needs you">
                    <NeedCardSkeleton />
                    <NeedCardSkeleton />
                  </div>
                ) : o.needs.length ? (
                  o.needs.map((n) => (
                    <NeedCard key={n.id} item={n} pending={o.pending.has(n.id)} notice={o.notices[n.id]} onAct={o.act} onDismiss={o.dismiss} />
                  ))
                ) : (
                  <div className={classes.allClear}>
                    <Frog size={40} />
                    <span>
                      <b>You're all caught up</b>
                      <small>New items show up here as they come in.</small>
                    </span>
                  </div>
                )}
                {!failed && !loadingNeeds ? <GitHubNote github={o.github} onRetry={o.retry} /> : null}
                {!failed && o.ready && o.schedulesError ? <Problem onRetry={o.retry}>Couldn't check your schedules.</Problem> : null}
              </>
            )}
          </section>

          <aside className={classes.rail} aria-label="Strandly's work">
            <RailSection
              title="Working on"
              count={ready ? o.activity.working.length : undefined}
              className={classes.workSection}
              end={
                <Link to={ROUTES.chats} className={classes.allTasks}>
                  All tasks
                </Link>
              }
            >
              {failed ? (
                <p className={classes.quiet}>Couldn't load what Strandly is working on.</p>
              ) : !o.ready ? (
                <WorkSkeleton />
              ) : rail.working.length ? (
                rail.working.map((r) => <WorkCard key={r.key} row={r} />)
              ) : (
                <p className={classes.quiet}>Nothing running right now.</p>
              )}
            </RailSection>

            <RailSection title="Done today" count={ready ? o.activity.done.length : undefined} className={classes.doneSection}>
              {failed ? (
                <p className={classes.quiet}>Couldn't load what Strandly finished today.</p>
              ) : !o.ready ? (
                <DoneSkeleton />
              ) : rail.done.length ? (
                <DoneList rows={rail.done} />
              ) : (
                <p className={classes.quiet}>Nothing finished yet today.</p>
              )}
            </RailSection>
            <Link to={ROUTES.chats} className={classes.phoneAll}>
              All tasks
              <IconChevronRight size={16} stroke={1.8} aria-hidden />
            </Link>
          </aside>
        </div>
      </div>
    </div>
  );
}
