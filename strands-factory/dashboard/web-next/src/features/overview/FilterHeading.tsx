/**
 * The Overview's first heading: the current filter (Needs you, or one reason) and its count. With
 * filters it is a button that opens a menu of every filter, each with its count.
 */
import { Button as AriaButton } from "react-aria-components";
import { IconChevronDown } from "@tabler/icons-react";
import { Menu } from "../../ui";
import { filterLabel, REASONS, type Filter } from "./buckets";
import classes from "./Reasons.module.css";

const FILTERS: readonly Filter[] = ["all", ...REASONS];

function Count({ n }: { n: number | undefined }) {
  return n === undefined ? null : <span className={classes.headingCount}>{n}</span>;
}

export function FilterHeading({
  value,
  counts,
  onChange,
}: {
  value: Filter;
  /** A filter without a count is still loading. */
  counts: Partial<Record<Filter, number>>;
  /** Absent when there is nothing to filter: the heading is plain text. */
  onChange?: (f: Filter) => void;
}) {
  const label = filterLabel(value);
  if (!onChange) {
    return (
      <h2 className={classes.heading}>
        {label}
        <Count n={counts[value]} />
      </h2>
    );
  }
  return (
    <h2 className={classes.heading}>
      <Menu
        label="Filter"
        width={250}
        onAction={(id) => {
          if (id !== value) onChange(id as Filter);
        }}
        items={FILTERS.map((f) => ({
          id: f,
          label: (
            <span className={classes.menuLabel}>
              {filterLabel(f)}
              <Count n={counts[f]} />
            </span>
          ),
          textValue: filterLabel(f),
          selected: f === value,
        }))}
        trigger={
          <AriaButton className={classes.headingButton}>
            {label}
            <Count n={counts[value]} />
            <IconChevronDown size={18} stroke={2} className={classes.caret} aria-hidden />
          </AriaButton>
        }
      />
    </h2>
  );
}
