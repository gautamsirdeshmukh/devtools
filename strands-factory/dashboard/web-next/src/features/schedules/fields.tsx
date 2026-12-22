/**
 * Schedule form controls beyond the shared ones: the timezone picker (the shared combo box over
 * the zone list) and the weekday picker, on React Aria Components.
 */
import { useMemo } from "react";
import { ToggleButton, ToggleButtonGroup } from "react-aria-components";
import { ComboBox } from "../../ui";
import { WEEKDAYS, type Weekday } from "./schedule";
import classes from "./schedules.module.css";

/** `America/New_York` → `America/New York`: what the picker shows and filters on. */
const zoneText = (tz: string) => tz.replace(/_/g, " ");

/** A timezone, searchable by any part of its name. */
export function ZoneField({ label, value, onChange, zones }: { label: string; value: string; onChange: (tz: string) => void; zones: string[] }) {
  const options = useMemo(() => zones.map((tz) => ({ id: tz, label: zoneText(tz) })), [zones]);
  return (
    <ComboBox
      label={label}
      value={value}
      onChange={onChange}
      options={options}
      buttonLabel="Show timezones"
      emptyText="No timezone matches"
      filter={(text, input) => text.toLowerCase().includes(input.trim().toLowerCase().replace(/_/g, " "))}
    />
  );
}

const DAY_NAMES: Record<Weekday, string> = {
  MON: "Monday",
  TUE: "Tuesday",
  WED: "Wednesday",
  THU: "Thursday",
  FRI: "Friday",
  SAT: "Saturday",
  SUN: "Sunday",
};

/** The day a weekly job runs on. */
export function DayPicker({ value, onChange }: { value: Weekday; onChange: (d: Weekday) => void }) {
  return (
    <ToggleButtonGroup
      aria-label="Day of the week"
      selectionMode="single"
      disallowEmptySelection
      selectedKeys={[value]}
      onSelectionChange={(keys) => {
        const next = [...keys][0];
        if (next !== undefined) onChange(String(next) as Weekday);
      }}
      className={classes.days}
    >
      {WEEKDAYS.map((d) => (
        <ToggleButton key={d} id={d} aria-label={DAY_NAMES[d]} className={classes.day}>
          {d.charAt(0) + d.slice(1, 3).toLowerCase()}
        </ToggleButton>
      ))}
    </ToggleButtonGroup>
  );
}
