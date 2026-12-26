/**
 * One packet (GET /api/pipelines/runs/{run_id}/packets/{seq}): its face (verdict + headline), the
 * items that need the owner with their choice buttons, the decision controls or the recorded
 * decision, what Approve publishes, and the details. Every packet text is agent-written: one-line
 * fields render as plain text, longer ones through `Markdown`, which renders no raw HTML and
 * drops unsafe link targets.
 */
import { useState } from "react";
import { Alert, Anchor, Badge, Button, Group, List, Paper, Stack, Text, Title } from "@mantine/core";
import { IconExternalLink } from "@tabler/icons-react";
import { useApi } from "../../api/ApiContext";
import { ApiError } from "../../api/errors";
import type { DecisionOutcome, NeedsYouItem, OwnerDecision, Packet, PacketDecision, PacketView as PacketViewData, RunSummary } from "../../api/types";
import { Markdown } from "../../components/Markdown";
import { Section } from "../../components/Section";
import { relTimeAgo } from "../../lib/format";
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
  TIER_COLORS,
  VERDICT_BADGES,
} from "./pipeline";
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
    <Paper className={classes.item} p="sm">
      <Stack gap={6}>
        <Group gap={6} wrap="nowrap" align="flex-start">
          <Badge size="sm" variant="light" radius="sm" color="orange" style={{ flexShrink: 0 }}>
            {NEEDS_YOU_LABELS[item.kind] ?? item.kind}
          </Badge>
          <Text size="sm" fw={600} className={classes.plain}>
            {item.summary}
          </Text>
        </Group>
        {item.detail ? <Markdown text={item.detail} /> : null}
        {onChoose ? (
          <Group gap={6}>
            {item.choices.map((choice, i) => (
              <Button
                key={i}
                size="compact-sm"
                radius="xl"
                variant={chosen === i ? "filled" : "default"}
                aria-pressed={chosen === i}
                disabled={disabled}
                onClick={() => onChoose(chosen === i ? undefined : i)}
              >
                {choice}
              </Button>
            ))}
          </Group>
        ) : decided !== undefined ? (
          <Text size="sm">
            Chose: <b>{decided}</b>
          </Text>
        ) : item.choices.length ? (
          <Text size="xs" c="dimmed">
            Choices: {item.choices.join(" · ")}
          </Text>
        ) : null}
      </Stack>
    </Paper>
  );
}

function RecordedDecision({ decision, decidedAt }: { decision: OwnerDecision; decidedAt: string | null }) {
  const color = { approve: "green", send_back: "blue", discard: "gray" }[decision.decision.kind];
  return (
    <Alert color={color} variant="light" title={decisionLine(decision)}>
      <Stack gap={4}>
        {decidedAt ? <Text size="sm">{relTimeAgo(decidedAt)}</Text> : null}
        {decision.decision.kind === "send_back" ? <pre className={classes.plain}>{decision.decision.notes}</pre> : null}
      </Stack>
    </Alert>
  );
}

function OnApprove({ actions }: { actions: Packet["on_approve"] }) {
  if (!actions.length)
    return (
      <Text size="sm" c="dimmed">
        Nothing: approving finishes the run without publishing.
      </Text>
    );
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
          <Text key={i} size="sm" className={classes.plain}>
            {summary}
          </Text>
        );
      })}
    </div>
  );
}

function Lines({ title, lines }: { title: string; lines: string[] }) {
  if (!lines.length) return null;
  return (
    <Stack gap={2}>
      <Text size="sm" fw={600}>
        {title}
      </Text>
      <List size="sm" spacing={2}>
        {lines.map((line, i) => (
          <List.Item key={i} className={classes.plain}>
            {line}
          </List.Item>
        ))}
      </List>
    </Stack>
  );
}

function hasDetails(d: Packet["details"]): boolean {
  return Boolean(d.changes.length || d.checks.length || d.findings.length || d.issue_drafts.length || d.review || safeHttpUrl(d.diff_url));
}

function Details({ details }: { details: Packet["details"] }) {
  const tiers = findingsByTier(details.findings);
  const diffUrl = safeHttpUrl(details.diff_url);
  return (
    <Stack gap="sm">
      <Lines title="Changes" lines={details.changes} />
      <Lines title="Checks" lines={details.checks} />
      {tiers.length ? (
        <Stack gap={4}>
          <Text size="sm" fw={600}>
            Findings
          </Text>
          {tiers.map(([tier, findings]) => (
            <Stack key={tier} gap={2}>
              {findings.map((f) => (
                <Group key={f.id} gap={6} wrap="nowrap" align="flex-start">
                  <Badge size="sm" variant="light" radius="sm" color={TIER_COLORS[tier]} style={{ flexShrink: 0 }}>
                    {tier}
                  </Badge>
                  <Text size="sm" className={classes.plain}>
                    {f.title}{" "}
                    <Text span size="xs" c="dimmed">
                      {f.status}
                    </Text>
                  </Text>
                </Group>
              ))}
            </Stack>
          ))}
        </Stack>
      ) : null}
      {details.issue_drafts.length ? (
        <Stack gap={4}>
          <Text size="sm" fw={600}>
            Issue drafts
          </Text>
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
        </Stack>
      ) : null}
      {details.review ? (
        <Stack gap={4}>
          <Text size="sm" fw={600}>
            Drafted review ({details.review.event.replace(/_/g, " ")})
          </Text>
          <Markdown text={details.review.body} />
          {details.review.comments.map((c, i) => (
            <Paper key={i} className={classes.item} p="xs">
              <Text size="xs" ff="monospace" className={classes.plain}>
                {c.path}:{c.line}
              </Text>
              <Markdown text={c.body} />
            </Paper>
          ))}
        </Stack>
      ) : null}
      {diffUrl ? (
        <Anchor href={diffUrl} target="_blank" rel="noopener noreferrer" size="sm">
          <Group gap={4}>
            View the diff <IconExternalLink size={14} />
          </Group>
        </Anchor>
      ) : null}
    </Stack>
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
    <Stack gap="md">
      <Stack gap={6}>
        <Group gap={6}>
          <Badge variant="light" radius="sm" color={verdict?.color ?? "gray"}>
            {verdict?.label ?? packet.verdict}
          </Badge>
          <Text size="xs" c="dimmed">
            packet #{view.seq} · {relTimeAgo(view.created_at)}
          </Text>
        </Group>
        <Title order={3} className={classes.plain} style={{ fontSize: "var(--mantine-font-size-lg)" }}>
          {packet.headline}
        </Title>
        <Text size="sm" c="dimmed" className={classes.plain}>
          {subjectUrl ? (
            <Anchor href={subjectUrl} target="_blank" rel="noopener noreferrer" size="sm">
              {packet.subject.repo}#{packet.subject.number}
            </Anchor>
          ) : (
            `${packet.subject.repo}#${packet.subject.number}`
          )}{" "}
          {packet.subject.title}
        </Text>
      </Stack>

      {outcome && !(outcome.accepted && view.decision) ? <DecisionResult outcome={outcome} /> : null}
      {view.decision ? <RecordedDecision decision={view.decision} decidedAt={view.decided_at} /> : null}
      {!view.decision && !decidable && !outcome ? (
        <Alert color="gray" variant="light" title="Not waiting for a decision">
          The run no longer waits on this packet.
        </Alert>
      ) : null}

      {packet.needs_you.length ? (
        <Section title="Needs you" description={decidable ? "Pick one choice per item, then decide below." : undefined}>
          <Stack gap="xs">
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
          </Stack>
        </Section>
      ) : null}

      {decidable ? (
        <Section title="Your decision">
          <DecisionPanel
            onApprove={packet.on_approve}
            needsYou={packet.needs_you}
            choices={choices}
            submitting={submitting}
            error={error}
            onDecide={decide}
          />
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
    </Stack>
  );
}
