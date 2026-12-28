/**
 * One packet (GET /api/pipelines/runs/{run_id}/packets/{seq}): its face (verdict + headline), the
 * items that need the owner with their choice buttons, the decision controls or the recorded
 * decision, what Approve publishes, and the details. Every packet text is agent-written: one-line
 * fields render as plain text, longer ones through `Markdown`, which renders no raw HTML and
 * drops unsafe link targets.
 */
import { useState } from "react";
import { IconExternalLink } from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import { ApiError } from "../../api/errors";
import type { DecisionOutcome, NeedsYouItem, OwnerDecision, Packet, PacketDecision, PacketView as PacketViewData, RunSummary } from "../../api/types";
import { Markdown } from "../../components/Markdown";
import { relTimeAgo } from "../../lib/format";
import { Button, StatusPill, type Status } from "../../ui";
import { DecisionPanel, DecisionResult } from "./DecisionPanel";
import {
  buildDecision,
  canDecide,
  decisionLine,
  findingsByTier,
  isOwnerOnly,
  NEEDS_YOU_LABELS,
  publishSummary,
  safeHttpUrl,
  TIER_TONES,
  VERDICT_BADGES,
} from "./pipeline";
import { Banner, Section } from "./parts";
import classes from "./pipelines.module.css";

function NeedsYouCard({
  item,
  chosen,
  decided,
  onChoose,
  disabled,
}: {
  item: NeedsYouItem;
  /** The chosen option's index while deciding. */
  chosen: number | undefined;
  /** The option the recorded decision chose, if any. */
  decided: string | undefined;
  /** Absent when the packet can't be decided. */
  onChoose?: (choice: number | undefined) => void;
  disabled: boolean;
}) {
  return (
    <div className={classes.item}>
      <div className={classes.finding}>
        <StatusPill status="needs">{NEEDS_YOU_LABELS[item.kind] ?? item.kind}</StatusPill>
        <b className={classes.plain}>{item.summary}</b>
      </div>
      {item.detail ? <Markdown text={item.detail} /> : null}
      {onChoose ? (
        <div className={classes.chips}>
          {item.choices.map((choice, i) => (
            <Button
              key={i}
              variant={chosen === i ? "primary" : "chip"}
              size="sm"
              aria-pressed={chosen === i}
              isDisabled={disabled}
              onPress={() => onChoose(chosen === i ? undefined : i)}
            >
              {choice}
            </Button>
          ))}
        </div>
      ) : decided !== undefined ? (
        <div className={classes.plain}>
          Chose: <b>{decided}</b>
        </div>
      ) : item.choices.length ? (
        <div className={classes.dim}>Choices: {item.choices.join(" · ")}</div>
      ) : null}
    </div>
  );
}

function RecordedDecision({ decision, decidedAt }: { decision: OwnerDecision; decidedAt: string | null }) {
  const tone: Status = { approve: "done", send_back: "running", discard: "none" }[decision.decision.kind] as Status;
  return (
    <Banner tone={tone} title={decisionLine(decision)}>
      {decidedAt ? <div className={classes.dim}>{relTimeAgo(decidedAt)}</div> : null}
      {decision.decision.kind === "send_back" ? <pre className={classes.plain}>{decision.decision.notes}</pre> : null}
    </Banner>
  );
}

function OnApprove({ actions }: { actions: Packet["on_approve"] }) {
  if (!actions.length) return <p className={classes.dim}>Nothing: approving finishes the run without publishing.</p>;
  return (
    <div className={classes.publish}>
      {actions.map((action, i) => {
        const { summary, body } = publishSummary(action);
        return body ? (
          <details key={i}>
            <summary>{summary}</summary>
            <div className={classes.publishBody}>
              <Markdown text={body} />
            </div>
          </details>
        ) : (
          <div key={i} className={classes.plain}>
            {summary}
          </div>
        );
      })}
    </div>
  );
}

function Lines({ title, lines }: { title: string; lines: string[] }) {
  if (!lines.length) return null;
  return (
    <div>
      <b className={classes.plain}>{title}</b>
      <ul className={classes.bullets}>
        {lines.map((line, i) => (
          <li key={i} className={classes.plain}>
            {line}
          </li>
        ))}
      </ul>
    </div>
  );
}

function hasDetails(d: Packet["details"]): boolean {
  return Boolean(d.changes.length || d.checks.length || d.findings.length || d.issue_drafts.length || d.review || safeHttpUrl(d.diff_url));
}

function Details({ details }: { details: Packet["details"] }) {
  const tiers = findingsByTier(details.findings);
  const diffUrl = safeHttpUrl(details.diff_url);
  return (
    <div className={classes.list}>
      <Lines title="Changes" lines={details.changes} />
      <Lines title="Checks" lines={details.checks} />
      {tiers.length ? (
        <div className={classes.list}>
          <b className={classes.plain}>Findings</b>
          {tiers.map(([tier, findings]) =>
            findings.map((f) => (
              <div key={f.id} className={classes.finding}>
                <StatusPill status={TIER_TONES[tier]}>{tier}</StatusPill>
                <span className={classes.plain}>
                  {f.title} <span className={classes.dim}>{f.status}</span>
                </span>
              </div>
            )),
          )}
        </div>
      ) : null}
      {details.issue_drafts.length ? (
        <div className={classes.list}>
          <b className={classes.plain}>Issue drafts</b>
          <div className={classes.publish}>
            {details.issue_drafts.map((issue, i) => (
              <details key={i}>
                <summary>
                  {issue.repo}: {issue.title}
                </summary>
                <div className={classes.publishBody}>
                  <Markdown text={issue.body} />
                </div>
              </details>
            ))}
          </div>
        </div>
      ) : null}
      {details.review ? (
        <div className={classes.list}>
          <b className={classes.plain}>Drafted review ({details.review.event.replace(/_/g, " ")})</b>
          <Markdown text={details.review.body} />
          {details.review.comments.map((c, i) => (
            <div key={i} className={classes.item}>
              <span className={`${classes.code} ${classes.plain}`}>
                {c.path}:{c.line}
              </span>
              <Markdown text={c.body} />
            </div>
          ))}
        </div>
      ) : null}
      {diffUrl ? (
        <Button variant="ghost" size="sm" href={diffUrl} icon={<IconExternalLink size={14} />}>
          View the diff
        </Button>
      ) : null}
    </div>
  );
}

function failureMessage(e: unknown): string {
  if (isOwnerOnly(e)) return "Only the deployment's owner can decide packets.";
  if (e instanceof ApiError) return e.serverError ?? e.message;
  return e instanceof Error ? e.message : String(e);
}

export function PacketView({ run, view, onReload }: { run: RunSummary; view: PacketViewData; onReload: () => void }) {
  const api = useApi();
  const { packet } = view;
  const decidable = canDecide(run, view);
  const [choices, setChoices] = useState<Record<number, number>>({});
  const [submitting, setSubmitting] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [outcome, setOutcome] = useState<DecisionOutcome | null>(null);
  const verdict = VERDICT_BADGES[packet.verdict];
  const subjectUrl = safeHttpUrl(packet.subject.url);
  const decidedChoice = (id: string) => view.decision?.items.find((i) => i.id === id)?.choice;

  const choose = (item: number, choice: number | undefined) =>
    setChoices((prev) => {
      const next = { ...prev };
      if (choice === undefined) delete next[item];
      else next[item] = choice;
      return next;
    });

  const decide = async (decision: PacketDecision): Promise<boolean> => {
    setSubmitting(true);
    setError(null);
    try {
      setOutcome(await api.decidePipelinePacket(view.run_id, view.seq, buildDecision(decision, choices, view.digest)));
      onReload();
      return true;
    } catch (e) {
      setError(failureMessage(e));
      return false;
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div>
      <Section title={`Packet #${view.seq}`}>
        <div className={classes.chips}>
          <StatusPill status={verdict?.tone ?? "none"}>{verdict?.label ?? packet.verdict}</StatusPill>
          <span className={classes.dim}>{relTimeAgo(view.created_at)}</span>
        </div>
        <h2 className={classes.headline}>{packet.headline}</h2>
        <div className={classes.dim}>
          {subjectUrl ? (
            <a href={subjectUrl} target="_blank" rel="noopener noreferrer">
              {packet.subject.repo}#{packet.subject.number}
            </a>
          ) : (
            `${packet.subject.repo}#${packet.subject.number}`
          )}{" "}
          {packet.subject.title}
        </div>

        {outcome && !(outcome.accepted && view.decision) ? <DecisionResult outcome={outcome} /> : null}
        {view.decision ? <RecordedDecision decision={view.decision} decidedAt={view.decided_at} /> : null}
        {!view.decision && !decidable && !outcome ? (
          <Banner tone="none" title="Not waiting for a decision">
            <div className={classes.dim}>The run no longer waits on this packet.</div>
          </Banner>
        ) : null}
      </Section>

      {packet.needs_you.length ? (
        <Section title="Needs you" hint={decidable ? "Pick one choice per item, then decide below." : undefined}>
          <div className={classes.list}>
            {packet.needs_you.map((item, i) => (
              <NeedsYouCard
                key={item.id}
                item={item}
                chosen={choices[i]}
                decided={decidedChoice(item.id)}
                onChoose={decidable ? (choice) => choose(i, choice) : undefined}
                disabled={submitting}
              />
            ))}
          </div>
        </Section>
      ) : null}

      {decidable ? (
        <Section title="Your decision">
          <DecisionPanel onApprove={packet.on_approve} needsYou={packet.needs_you} choices={choices} submitting={submitting} error={error} onDecide={decide} />
        </Section>
      ) : null}

      <Section title="What Approve publishes">
        <OnApprove actions={packet.on_approve} />
      </Section>

      {hasDetails(packet.details) ? (
        <Section title="Details">
          <Details details={packet.details} />
        </Section>
      ) : null}
    </div>
  );
}
