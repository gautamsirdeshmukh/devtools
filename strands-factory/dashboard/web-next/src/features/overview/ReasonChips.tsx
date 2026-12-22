/**
 * The Overview's filter chips: All (what needs you) or one reason, each with its count. One row
 * that scrolls sideways on narrow screens, fading at the edge that has more.
 */
import { useEffect, useRef, useState, type RefObject } from "react";
import { ToggleButton, ToggleButtonGroup } from "react-aria-components";
import { IconCheck } from "@tabler/icons-react";
import { REASON_META, REASONS, type Filter } from "./buckets";
import classes from "./Reasons.module.css";

const FILTERS: readonly Filter[] = ["all", ...REASONS];

type Fade = "none" | "start" | "end" | "both";

/** Which edges of a sideways scroller have more to show. */
function useEdgeFade(ref: RefObject<HTMLElement | null>): Fade {
  const [fade, setFade] = useState<Fade>("none");
  useEffect(() => {
    const el = ref.current;
    if (!el) return;
    const update = () => {
      const start = el.scrollLeft > 1;
      const end = el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
      setFade(start && end ? "both" : start ? "start" : end ? "end" : "none");
    };
    update();
    el.addEventListener("scroll", update, { passive: true });
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => {
      el.removeEventListener("scroll", update);
      observer.disconnect();
    };
  }, [ref]);
  return fade;
}

export function ReasonChips({
  value,
  onChange,
  counts,
}: {
  value: Filter;
  onChange: (f: Filter) => void;
  /** Null while loading: the chips show without numbers. */
  counts: Record<Filter, number> | null;
}) {
  const rail = useRef<HTMLDivElement>(null);
  const fade = useEdgeFade(rail);

  // A chip picked from the URL may start out of view on a phone (counts arriving widen every chip):
  // center it, so its neighbors show past the fades.
  const counted = counts !== null;
  useEffect(() => {
    const el = rail.current;
    const chip = el?.querySelector<HTMLElement>("[data-selected]");
    if (!el || !chip) return;
    const edge = 48; // the fade's width (Reasons.module.css)
    const hidden = chip.offsetLeft < el.scrollLeft + edge || chip.offsetLeft + chip.offsetWidth > el.scrollLeft + el.clientWidth - edge;
    if (hidden) el.scrollLeft = chip.offsetLeft + chip.offsetWidth / 2 - el.clientWidth / 2;
  }, [value, counted]);

  return (
    <div ref={rail} className={classes.rail} data-fade={fade}>
      <ToggleButtonGroup
        aria-label="Filter"
        selectionMode="single"
        disallowEmptySelection
        selectedKeys={[value]}
        onSelectionChange={(keys) => {
          const next = [...keys][0];
          if (next !== undefined && next !== value) onChange(String(next) as Filter);
        }}
        className={classes.chips}
      >
        {FILTERS.map((f) => (
          <ToggleButton key={f} id={f} className={classes.chip}>
            {({ isSelected }) => (
              <>
                {isSelected ? <IconCheck size={15} stroke={2.2} className={classes.check} aria-hidden /> : null}
                <span>{f === "all" ? "All" : REASON_META[f].filter}</span>
                {counts ? <span className={classes.count}>{counts[f]}</span> : null}
              </>
            )}
          </ToggleButton>
        ))}
      </ToggleButtonGroup>
    </div>
  );
}
