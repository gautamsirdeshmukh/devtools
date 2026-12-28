/**
 * The owner's decision on an awaiting packet: Approve (confirming what it publishes), Send back
 * (notes required) or Discard (confirmed). The parent sends the request and owns `submitting`, so
 * the needs-you choice buttons lock with these.
 */
import { useState } from "react";
import { IconArrowBackUp, IconCheck, IconTrash } from "@tabler/icons-react";
import type { DecisionOutcome, NeedsYouItem, PacketDecision, PublishAction } from "../../api/types";
import { Button, Sheet, TextField } from "../../ui";
import { Banner } from "./parts";
import { NOTES_MAX, notesError, outcomeSummary, publishSummary } from "./pipeline";
import classes from "./pipelines.module.css";

type Asking = PacketDecision["kind"] | null;

export function DecisionResult({ outcome }: { outcome: DecisionOutcome }) {
  const { tone, title, message } = outcomeSummary(outcome);
  return (
    <Banner tone={tone} title={title}>
      <div className={classes.plain}>{message}</div>
    </Banner>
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
  const notesProblem = notesError(notes);
  const chosen = chosenLines(needsYou, choices);
  const unanswered = needsYou.length - chosen.length;

  const errorBlock = error ? (
    <Banner tone="failed" title="The decision was not sent">
      <div className={classes.plain}>{error}</div>
    </Banner>
  ) : null;

  const decide = async (decision: PacketDecision) => {
    if (await onDecide(decision)) setAsking(null);
  };

  const confirm = () => {
    if (asking === "approve") void decide({ kind: "approve" });
    else if (asking === "discard") void decide({ kind: "discard" });
    else if (asking === "send_back" && !notesProblem) void decide({ kind: "send_back", notes });
  };

  return (
    <div className={classes.list}>
      <div className={classes.actions}>
        <Button variant="primary" icon={<IconCheck size={16} />} onPress={() => setAsking("approve")} isDisabled={submitting}>
          Approve
        </Button>
        <Button icon={<IconArrowBackUp size={16} />} onPress={() => setAsking("send_back")} isDisabled={submitting}>
          Send back
        </Button>
        <Button danger icon={<IconTrash size={16} />} onPress={() => setAsking("discard")} isDisabled={submitting}>
          Discard
        </Button>
      </div>
      {unanswered > 0 ? (
        <p className={classes.dim}>
          {unanswered} of {needsYou.length} items have no choice; the decision goes without one for them.
        </p>
      ) : null}
      {asking ? null : errorBlock}

      <Sheet isOpen={asking !== null} onOpenChange={(open) => !open && !submitting && setAsking(null)} title={asking ? SHEET_TITLES[asking] : ""}>
        <div className={classes.sheetBody}>
          {asking === "approve" ? (
            onApprove.length ? (
              <div>
                <div className={classes.plain}>Approve publishes exactly this:</div>
                <ul className={classes.bullets}>
                  {onApprove.map((action, i) => (
                    <li key={i}>{publishSummary(action).summary}</li>
                  ))}
                </ul>
              </div>
            ) : (
              <div className={classes.plain}>Approve publishes nothing; the run finishes.</div>
            )
          ) : null}
          {asking === "send_back" ? (
            <TextField
              label="What should change"
              description="The run goes back into the pipeline with these notes."
              multiline
              rows={5}
              value={notes}
              onChange={setNotes}
              error={notes ? notesProblem : null}
              maxLength={NOTES_MAX}
              isDisabled={submitting}
              autoFocus
            />
          ) : null}
          {asking === "discard" ? <div className={classes.plain}>The run stops without publishing anything.</div> : null}
          {asking && chosen.length ? (
            <div>
              <div className={classes.plain}>With your choices:</div>
              <ul className={classes.bullets}>
                {chosen.map((line) => (
                  <li key={line}>{line}</li>
                ))}
              </ul>
            </div>
          ) : null}
          {errorBlock}
          <div className={classes.sheetFoot}>
            <Button onPress={() => setAsking(null)} isDisabled={submitting}>
              Cancel
            </Button>
            <Button
              variant="primary"
              danger={asking === "discard"}
              isDisabled={submitting || (asking === "send_back" && notesProblem !== null)}
              onPress={confirm}
            >
              {submitting ? "Sending…" : asking ? CONFIRM_LABELS[asking] : ""}
            </Button>
          </div>
        </div>
      </Sheet>
    </div>
  );
}

const SHEET_TITLES: Record<PacketDecision["kind"], string> = {
  approve: "Approve and publish?",
  send_back: "Send back",
  discard: "Discard this run?",
};

const CONFIRM_LABELS: Record<PacketDecision["kind"], string> = {
  approve: "Approve",
  send_back: "Send back",
  discard: "Discard",
};
