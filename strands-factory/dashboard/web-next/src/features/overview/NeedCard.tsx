/** One Needs-you card: where it comes from, why it needs you, one line, and the buttons that handle it. */
import { Fragment, useId, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { IconClockHour4, IconX } from "@tabler/icons-react";
import { relTime } from "../../lib/format";
import { Button, Frog, Spinner } from "../../ui";
import type { NeedAction, NeedItem } from "./data";
import classes from "./Overview.module.css";

/** Text with `backtick` spans rendered as code. */
export function InlineText({ text }: { text: string }) {
  const parts = text.split(/(`[^`\n]+`)/);
  return (
    <>
      {parts.map((p, i) =>
        p.length > 2 && p.startsWith("`") && p.endsWith("`") ? <code key={i}>{p.slice(1, -1)}</code> : <Fragment key={i}>{p}</Fragment>,
      )}
    </>
  );
}

function GitHubMark() {
  return (
    <svg viewBox="0 0 16 16" width={20} height={20} fill="currentColor" aria-hidden>
      <path d="M8 0C3.58 0 0 3.58 0 8c0 3.54 2.29 6.53 5.47 7.59.4.07.55-.17.55-.38 0-.19-.01-.82-.01-1.49-2.01.37-2.53-.49-2.69-.94-.09-.23-.48-.94-.82-1.13-.28-.15-.68-.52-.01-.53.63-.01 1.08.58 1.23.82.72 1.21 1.87.87 2.33.66.07-.52.28-.87.51-1.07-1.78-.2-3.64-.89-3.64-3.95 0-.87.31-1.59.82-2.15-.08-.2-.36-1.02.08-2.12 0 0 .67-.21 2.2.82.64-.18 1.32-.27 2-.27.68 0 1.36.09 2 .27 1.53-1.04 2.2-.82 2.2-.82.44 1.1.16 1.92.08 2.12.51.56.82 1.27.82 2.15 0 3.07-1.87 3.75-3.65 3.95.29.25.54.73.54 1.48 0 1.07-.01 1.93-.01 2.2 0 .21.15.46.55.38A8.013 8.013 0 0016 8c0-4.42-3.58-8-8-8z" />
    </svg>
  );
}

function SourceIcon({ item }: { item: NeedItem }) {
  let icon: ReactNode;
  let tone: string;
  let label: string;
  if (item.kind === "run") {
    icon = <Frog size={23} />;
    tone = classes.srcChat;
    label = "Strandly chat";
  } else if (item.kind === "schedule") {
    icon = <IconClockHour4 size={19} stroke={1.8} aria-hidden />;
    tone = classes.srcSchedule;
    label = "Schedule";
  } else {
    icon = <GitHubMark />;
    tone = classes.srcGithub;
    label = "GitHub";
  }
  return (
    <span className={`${classes.src} ${tone}`} role="img" aria-label={label}>
      {icon}
    </span>
  );
}

export function NeedCard({
  item,
  pending,
  notice,
  onAct,
  onDismiss,
}: {
  item: NeedItem;
  pending: boolean;
  notice?: string;
  onAct: (item: NeedItem, action: NeedAction) => void;
  onDismiss: (item: NeedItem) => void;
}) {
  const navigate = useNavigate();
  const titleId = useId();
  const press = (action: NeedAction) => {
    if (action.type === "open") navigate(action.to);
    else if (action.type === "external") window.open(action.href, "_blank", "noopener,noreferrer");
    else onAct(item, action);
  };
  const launches = (a: NeedAction) => a.type === "ask" || a.type === "run";
  const button = (action: NeedAction, variant: "primary" | "secondary") => (
    <Button
      variant={variant}
      className={classes.action}
      onPress={() => press(action)}
      isDisabled={pending && launches(action)}
      icon={pending && launches(action) ? <Spinner label="Sending" /> : undefined}
    >
      {action.label}
    </Button>
  );

  return (
    <article className={classes.card} aria-labelledby={titleId}>
      <SourceIcon item={item} />
      <div className={classes.cardBody}>
        <div className={classes.cardHead}>
          <h3 id={titleId} className={classes.cardTitle}>
            {item.title}
          </h3>
          <time className={classes.time} dateTime={item.at}>
            {relTime(item.at)}
          </time>
        </div>
        <div className={classes.cardMeta}>
          <span className={classes.why}>{item.reason}</span>
          <span>{item.where}</span>
        </div>
        <p className={classes.cardText}>
          <InlineText text={item.text} />
        </p>
      </div>
      <div className={classes.cardFoot}>
        <div className={classes.cardActions}>
          {button(item.primary, "primary")}
          {button(item.secondary, "secondary")}
          <Button
            variant="ghost"
            className={classes.dismiss}
            onPress={() => onDismiss(item)}
            aria-label={`Dismiss: ${item.title}`}
            icon={<IconX size={14} stroke={2} aria-hidden />}
          >
            <span className={classes.dismissText}>Dismiss</span>
          </Button>
        </div>
        {notice ? (
          <p className={classes.notice} role="status">
            {notice}
          </p>
        ) : null}
      </div>
    </article>
  );
}

export function NeedCardSkeleton() {
  return (
    <div className={`${classes.card} ${classes.skeletonCard}`} aria-hidden>
      <span className={`${classes.src} ${classes.bone}`} />
      <div className={classes.cardBody}>
        <span className={classes.bone} style={{ width: "55%", height: 16 }} />
        <span className={classes.bone} style={{ width: "30%", height: 12, marginTop: 10 }} />
        <span className={classes.bone} style={{ width: "90%", height: 12, marginTop: 14 }} />
        <span className={classes.bone} style={{ width: "70%", height: 12, marginTop: 8 }} />
      </div>
    </div>
  );
}
