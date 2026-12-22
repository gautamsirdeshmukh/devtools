/**
 * A value between − and + on a control track (Settings' text sizes). Screen readers meet it as
 * one spin button: arrow keys step it, Home and End jump to the ends; the buttons are for pointers.
 */
import type React from "react";
import { IconMinus, IconPlus } from "@tabler/icons-react";
import { Button } from "react-aria-components";
import classes from "./Stepper.module.css";

export function Stepper({
  label,
  value,
  min,
  max,
  step,
  format,
  onChange,
}: {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  format: (v: number) => string;
  onChange: (v: number) => void;
}) {
  const set = (v: number) => {
    const next = Math.round(Math.min(max, Math.max(min, v)) * 100) / 100;
    if (next !== value) onChange(next);
  };
  const onKeyDown = (e: React.KeyboardEvent) => {
    const keys: Record<string, number> = { ArrowUp: value + step, ArrowRight: value + step, ArrowDown: value - step, ArrowLeft: value - step, PageUp: value + step * 4, PageDown: value - step * 4, Home: min, End: max };
    if (!(e.key in keys)) return;
    e.preventDefault();
    set(keys[e.key]);
  };
  return (
    <div className={classes.track}>
      <Button excludeFromTabOrder aria-hidden className={classes.btn} isDisabled={value <= min} onPress={() => set(value - step)}>
        <IconMinus size={14} stroke={2} />
      </Button>
      <div
        role="spinbutton"
        tabIndex={0}
        aria-label={label}
        aria-valuemin={min}
        aria-valuemax={max}
        aria-valuenow={value}
        aria-valuetext={format(value)}
        className={classes.value}
        onKeyDown={onKeyDown}
      >
        {format(value)}
      </div>
      <Button excludeFromTabOrder aria-hidden className={classes.btn} isDisabled={value >= max} onPress={() => set(value + step)}>
        <IconPlus size={14} stroke={2} />
      </Button>
    </div>
  );
}
