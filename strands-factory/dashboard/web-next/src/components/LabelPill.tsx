/**
 * LabelPill / LabelPills: how a GitHub label renders in the Issues and Pull requests screens. `dot`
 * (the default) is a quiet tag with the label's color as a dot; `filled` uses the label color as the
 * background with black or white text, as GitHub does. `LabelPills` caps a row at `max` and says
 * "+N" for the rest.
 */
import { labelBg, labelTextColor, type GhLabel } from "../lib/labelColor";
import classes from "./LabelPill.module.css";

export function LabelPill({ label, variant = "dot" }: { label: GhLabel; variant?: "dot" | "filled" }) {
  if (variant === "filled") {
    return (
      <span
        className={`${classes.pill} ${classes.pillFilled}`}
        style={{ background: labelBg(label.color), color: labelTextColor(label.color) }}
        title={label.name}
      >
        {label.name}
      </span>
    );
  }
  return (
    <span className={classes.pill} title={label.name}>
      <LabelDot color={label.color} />
      <span className={classes.name}>{label.name}</span>
    </span>
  );
}

/** Just the colored dot (for pickers and compact rows). */
export function LabelDot({ color }: { color: string }) {
  return <span className={classes.dot} style={{ background: labelBg(color) }} aria-hidden />;
}

export function LabelPills({
  labels,
  max = 6,
  variant = "dot",
}: {
  labels: GhLabel[];
  max?: number;
  variant?: "dot" | "filled";
}) {
  if (!labels.length) return null;
  const shown = labels.slice(0, max);
  return (
    <span className={classes.list}>
      {shown.map((l) => (
        <LabelPill key={l.name} label={l} variant={variant} />
      ))}
      {labels.length > max ? <span className={classes.more}>+{labels.length - max}</span> : null}
    </span>
  );
}
