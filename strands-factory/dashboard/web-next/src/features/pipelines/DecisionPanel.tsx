/**
 * The owner's decision on an awaiting packet: Approve (confirming what it publishes), Send back
 * (notes required) or Discard (confirmed). The parent sends the request and owns `submitting`, so
 * the needs-you choice buttons lock with these.
 */
import { useState } from "react";
import { Alert, Button, Group, List, Modal, Stack, Text, Textarea } from "@mantine/core";
import { IconArrowBackUp, IconCheck, IconTrash } from "@tabler/icons-react";
import type { DecisionOutcome, NeedsYouItem, PacketDecision, PublishAction } from "../../api/types";
import { NOTES_MAX, notesError, outcomeSummary, publishSummary } from "./pipeline";

type Asking = PacketDecision["kind"] | null;

export function DecisionResult({ outcome }: { outcome: DecisionOutcome }) {
  const { color, title, message } = outcomeSummary(outcome);
  return (
    <Alert color={color} variant="light" title={title}>
      {message}
    </Alert>
  );
}

/** The chosen options, as "item summary: choice" lines. */
function chosenLines(needsYou: NeedsYouItem[], choices: Readonly<Record<number, number>>): string[] {
  return Object.entries(choices).map(([item, choice]) => {
    const need = needsYou[Number(item)];
    return `${need.summary}: ${need.choices[choice]}`;
  });
}

export function DecisionPanel({
  onApprove,
  needsYou,
  choices,
  submitting,
  error,
  onDecide,
}: {
  onApprove: PublishAction[];
  needsYou: NeedsYouItem[];
  choices: Readonly<Record<number, number>>;
  submitting: boolean;
  error: string | null;
  /** Sends the decision; resolves true when the server answered (accepted or not). */
  onDecide: (decision: PacketDecision) => Promise<boolean>;
}) {
  const [asking, setAsking] = useState<Asking>(null);
  const [notes, setNotes] = useState("");
  const [notesTouched, setNotesTouched] = useState(false);
  const notesProblem = notesError(notes);
  const chosen = chosenLines(needsYou, choices);
  const unanswered = needsYou.length - chosen.length;

  const errorBlock = error ? (
    <Alert color="red" variant="light" title="The decision was not sent">
      {error}
    </Alert>
  ) : null;

  const decide = async (decision: PacketDecision) => {
    if (await onDecide(decision)) setAsking(null);
  };

  return (
    <Stack gap="xs">
      <Group gap="xs">
        <Button leftSection={<IconCheck size={16} />} color="green" onClick={() => setAsking("approve")} disabled={submitting}>
          Approve
        </Button>
        <Button variant="light" leftSection={<IconArrowBackUp size={16} />} onClick={() => setAsking("send_back")} disabled={submitting}>
          Send back
        </Button>
        <Button variant="light" color="red" leftSection={<IconTrash size={16} />} onClick={() => setAsking("discard")} disabled={submitting}>
          Discard
        </Button>
      </Group>
      {unanswered > 0 ? (
        <Text size="xs" c="dimmed">
          {unanswered} of {needsYou.length} items have no choice; the decision goes without one for them.
        </Text>
      ) : null}
      {asking ? null : errorBlock}

      <Modal opened={asking !== null} onClose={() => !submitting && setAsking(null)} title={asking ? MODAL_TITLES[asking] : ""} centered>
        <Stack gap="md">
          {asking === "approve" ? (
            onApprove.length ? (
              <Stack gap={4}>
                <Text size="sm">Approve publishes exactly this:</Text>
                <List size="sm" spacing={2}>
                  {onApprove.map((action, i) => (
                    <List.Item key={i}>{publishSummary(action).summary}</List.Item>
                  ))}
                </List>
              </Stack>
            ) : (
              <Text size="sm">Approve publishes nothing; the run finishes.</Text>
            )
          ) : null}
          {asking === "send_back" ? (
            <Textarea
              label="What should change"
              description="The run goes back into the pipeline with these notes."
              required
              autosize
              minRows={4}
              maxRows={12}
              value={notes}
              onChange={(e) => setNotes(e.currentTarget.value)}
              onBlur={() => setNotesTouched(true)}
              error={notesTouched ? notesProblem : null}
              maxLength={NOTES_MAX}
              disabled={submitting}
              data-autofocus
            />
          ) : null}
          {asking === "discard" ? <Text size="sm">The run stops without publishing anything.</Text> : null}
          {asking && chosen.length ? (
            <Stack gap={4}>
              <Text size="sm">With your choices:</Text>
              <List size="sm" spacing={2}>
                {chosen.map((line) => (
                  <List.Item key={line}>{line}</List.Item>
                ))}
              </List>
            </Stack>
          ) : null}
          {errorBlock}
          <Group justify="flex-end">
            <Button variant="default" onClick={() => setAsking(null)} disabled={submitting}>
              Cancel
            </Button>
            <Button
              color={asking === "discard" ? "red" : asking === "approve" ? "green" : undefined}
              loading={submitting}
              disabled={asking === "send_back" && notesProblem !== null}
              onClick={() => {
                if (asking === "approve") void decide({ kind: "approve" });
                else if (asking === "discard") void decide({ kind: "discard" });
                else if (asking === "send_back" && !notesProblem) void decide({ kind: "send_back", notes });
              }}
            >
              {asking ? CONFIRM_LABELS[asking] : ""}
            </Button>
          </Group>
        </Stack>
      </Modal>
    </Stack>
  );
}

const MODAL_TITLES: Record<PacketDecision["kind"], string> = {
  approve: "Approve and publish?",
  send_back: "Send back",
  discard: "Discard this run?",
};

const CONFIRM_LABELS: Record<PacketDecision["kind"], string> = {
  approve: "Approve",
  send_back: "Send back",
  discard: "Discard",
};
