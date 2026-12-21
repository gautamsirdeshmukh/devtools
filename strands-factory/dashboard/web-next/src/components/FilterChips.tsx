/**
 * FilterChips: the quick-filter row of the GitHub lists. A single-choice group of quiet pills on
 * React Aria's ToggleButtonGroup (arrow keys move between chips, the active chip is `value`), with an
 * optional count per chip. `scroll` keeps one row that scrolls sideways; `wrap` lets chips flow.
 */
import { ToggleButton, ToggleButtonGroup } from "react-aria-components";
import classes from "./FilterChips.module.css";

/** Sentinel value for the "everything" option (e.g. "All repos"); map it back to `null` in `onChange`. */
export const ALL = "*";

export interface FilterChipOption<V extends string> {
  value: V;
  label: string;
  /** Count after the label (omitted when undefined). */
  count?: number;
  /** Not selectable right now (e.g. a viewer-only filter with no token); `title` says why. */
  disabled?: boolean;
  title?: string;
}

export function FilterChips<V extends string>({
  value,
  onChange,
  options,
  layout = "scroll",
  ariaLabel = "Filter",
}: {
  value: V;
  onChange: (value: V) => void;
  options: readonly FilterChipOption<V>[];
  layout?: "wrap" | "scroll";
  ariaLabel?: string;
}) {
  return (
    <ToggleButtonGroup
      aria-label={ariaLabel}
      selectionMode="single"
      disallowEmptySelection
      selectedKeys={[value]}
      onSelectionChange={(keys) => {
        const next = [...keys][0];
        if (next !== undefined && next !== value) onChange(String(next) as V);
      }}
      className={layout === "scroll" ? classes.rail : classes.wrap}
    >
      {options.map((o) => (
        <ToggleButton key={o.value} id={o.value} isDisabled={o.disabled} className={classes.chip}>
          <span title={o.title}>{o.label}</span>
          {o.count !== undefined ? <span className={classes.count}>{o.count}</span> : null}
        </ToggleButton>
      ))}
    </ToggleButtonGroup>
  );
}
