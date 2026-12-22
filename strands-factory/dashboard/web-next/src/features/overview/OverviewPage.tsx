/**
 * Overview, the portal's home: a greeting and one-line summary, a composer, filter chips, then what
 * needs you (each card with the buttons that handle it), what Strandly is working on, and what it
 * finished today. A reason chip swaps those for every open item with that reason (`?filter=`).
 */
import { useId, type ReactNode } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { IconAlertCircle, IconBrandGithub } from "@tabler/icons-react";
import { useDataSource } from "../../api/ApiContext";
import { useUser } from "../../auth/auth";
import { settingsPath } from "../settings/sections";
import { Button, Count, Frog } from "../../ui";
import { ActivityList, ActivitySkeleton } from "./ActivityList";
import { bucketSearchUrl, filterRows, parseFilter, REASON_META, type Filter, type Reason } from "./buckets";
import { Composer } from "./Composer";
import { firstName, greeting, summarySentence } from "./data";
import { NeedCard, NeedCardSkeleton } from "./NeedCard";
import { ReasonChips } from "./ReasonChips";
import { ReasonList, ReasonSkeleton } from "./ReasonList";
import { useBuckets, type BucketsModel } from "./useBuckets";
import { useOverview, type GitHubState } from "./useOverview";
import classes from "./Overview.module.css";

function Section({ title, count, children }: { title: string; count?: number; children: ReactNode }) {
  const id = useId();
  return (
    <section className={classes.section} aria-labelledby={id}>
      <h2 id={id} className={classes.sectionTitle}>
        {title}
        {count ? <Count n={count} label={`${count} ${count === 1 ? "item" : "items"}`} /> : null}
      </h2>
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

function ReasonSection({ reason, buckets }: { reason: Reason; buckets: BucketsModel }) {
  const { state } = buckets;
  return (
    <section className={classes.section} aria-label={REASON_META[reason].filter}>
      {state.status === "ready" ? (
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
      )}
    </section>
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
  const pick = (f: Filter) => setParams(f === "all" ? {} : { filter: f }, { replace: true });
  const counts = buckets.state.status === "ready" ? { all: buckets.state.rows.length, ...buckets.state.counts } : null;
  // The demo identity is not a person to greet.
  const name = useDataSource() === "mock" ? null : firstName(user);
  const date = new Date(o.now);
  const loadingNeeds = !o.ready || o.github.status === "loading";
  const failed = !o.ready && !!o.sessionsError;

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

        {filters ? <ReasonChips value={filter} onChange={pick} counts={counts} /> : null}

        {filter !== "all" ? (
          <ReasonSection reason={filter} buckets={buckets} />
        ) : (
          <>
            <Section title="Needs you" count={loadingNeeds ? 0 : o.needs.length}>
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
            </Section>

            <Section title="Strandly is working on">
              {failed ? (
                <p className={classes.quiet}>Couldn't load what Strandly is working on.</p>
              ) : !o.ready ? (
                <ActivitySkeleton />
              ) : o.activity.working.length ? (
                <ActivityList rows={o.activity.working} status="running" />
              ) : (
                <p className={classes.quiet}>Nothing running right now.</p>
              )}
            </Section>

            <Section title="Done today">
              {failed ? (
                <p className={classes.quiet}>Couldn't load what Strandly finished today.</p>
              ) : !o.ready ? (
                <ActivitySkeleton />
              ) : o.activity.done.length ? (
                <ActivityList rows={o.activity.done} status="done" />
              ) : (
                <p className={classes.quiet}>Nothing finished yet today.</p>
              )}
            </Section>
          </>
        )}
      </div>
    </div>
  );
}
