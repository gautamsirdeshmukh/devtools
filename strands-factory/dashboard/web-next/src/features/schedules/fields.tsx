/**
 * The schedule form's own controls, on React Aria Components: option chips and cards (radio
 * groups), an inline pill select (time, hours), the weekday picker, the timezone as a quiet link
 * that opens a searchable list, and the "Start turned off" box.
 */
import { useMemo, useState, type ReactNode } from "react";
import {
  Autocomplete,
  Button as AriaButton,
  Checkbox,
  Dialog,
  DialogTrigger,
  Input,
  ListBox,
  ListBoxItem,
  Popover,
  Radio,
  RadioGroup,
  SearchField,
  Select,
  SelectValue,
  ToggleButton,
  ToggleButtonGroup,
} from "react-aria-components";
import { IconCheck, IconChevronDown, IconSearch } from "@tabler/icons-react";
import controls from "../../ui/controls.module.css";
import { zoneWords } from "./runs";
import { browserTimezone, timezoneOptions, WEEKDAYS, type Weekday } from "./schedule";
import classes from "./form.module.css";

/** A row of mutually exclusive choices drawn as chips, the chosen one checked. */
export function ChoiceChips<T extends string>({
  labelledBy,
  value,
  onChange,
  options,
}: {
  labelledBy: string;
  value: T;
  onChange: (v: T) => void;
  options: readonly { value: T; label: string }[];
}) {
  return (
    <RadioGroup aria-labelledby={labelledBy} value={value} onChange={(v) => onChange(v as T)} orientation="horizontal" className={classes.chips}>
      {options.map((o) => (
        <Radio key={o.value} value={o.value} className={classes.chip}>
          {({ isSelected }) => (
            <>
              {isSelected ? <IconCheck size={14} stroke={2} aria-hidden /> : null}
              {o.label}
            </>
          )}
        </Radio>
      ))}
    </RadioGroup>
  );
}

export interface CardOption<T extends string> {
  value: T;
  icon: ReactNode;
  title: string;
  description: string;
}

/** Mutually exclusive choices drawn as cards with a radio mark, a title and one line under it. */
export function ChoiceCards<T extends string>({
  labelledBy,
  value,
  onChange,
  options,
}: {
  labelledBy: string;
  value: T;
  onChange: (v: T) => void;
  options: readonly CardOption<T>[];
}) {
  return (
    <RadioGroup aria-labelledby={labelledBy} value={value} onChange={(v) => onChange(v as T)} className={classes.cards}>
      {options.map((o) => (
        <Radio key={o.value} value={o.value} className={classes.choice} aria-label={`${o.title}: ${o.description}`}>
          <span className={classes.radioMark} aria-hidden />
          <span className={classes.cardText}>
            <b>
              {o.icon}
              {o.title}
            </b>
            <small>{o.description}</small>
          </span>
        </Radio>
      ))}
    </RadioGroup>
  );
}

/** One choice from a short list, drawn as an inline pill: "[clock] 9:00 AM ⌄". */
export function PillSelect<T extends string>({
  label,
  value,
  onChange,
  options,
  icon,
}: {
  label: string;
  value: T;
  onChange: (v: T) => void;
  options: readonly { id: T; label: string }[];
  icon?: ReactNode;
}) {
  return (
    <Select aria-label={label} selectedKey={value} onSelectionChange={(k) => k !== null && onChange(String(k) as T)}>
      <AriaButton className={classes.pill}>
        {icon}
        <SelectValue className={classes.pillValue} />
        <IconChevronDown size={14} stroke={1.8} aria-hidden className={classes.pillChevron} />
      </AriaButton>
      <Popover className={controls.listPopover} offset={6}>
        <ListBox className={controls.listBox} items={options}>
          {(o) => (
            <ListBoxItem id={o.id} textValue={o.label} className={controls.option}>
              {({ isSelected }) => (
                <>
                  <span className={controls.optionText}>{o.label}</span>
                  {isSelected ? <IconCheck size={16} stroke={2} className={controls.optionCheck} aria-hidden /> : null}
                </>
              )}
            </ListBoxItem>
          )}
        </ListBox>
      </Popover>
    </Select>
  );
}

/** "09:30" → "9:30 AM". */
export function clockLabel(hhmm: string): string {
  const [h, m] = hhmm.split(":").map(Number);
  if (!Number.isFinite(h) || !Number.isFinite(m)) return hhmm;
  return `${h % 12 === 0 ? 12 : h % 12}:${String(m).padStart(2, "0")} ${h < 12 ? "AM" : "PM"}`;
}

const QUARTER_HOURS = Array.from({ length: 96 }, (_, i) => `${String(Math.floor(i / 4)).padStart(2, "0")}:${String((i % 4) * 15).padStart(2, "0")}`);

/** Every quarter hour, plus `current` in its place when it falls between them. */
export function timeOptions(current: string): { id: string; label: string }[] {
  const times = QUARTER_HOURS.includes(current) || !/^\d{2}:\d{2}$/.test(current) ? QUARTER_HOURS : [...QUARTER_HOURS, current].sort();
  return times.map((t) => ({ id: t, label: clockLabel(t) }));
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

/** The day a weekly job runs on, as a row of initials. */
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
          {d.charAt(0)}
        </ToggleButton>
      ))}
    </ToggleButtonGroup>
  );
}

/** `America/New_York` → `America/New York`: what the list shows and filters on. */
const zoneText = (tz: string) => tz.replace(/_/g, " ");
const zoneMatches = (text: string, input: string) => text.toLowerCase().includes(input.trim().toLowerCase().replace(/_/g, " "));

/** The job's timezone as a quiet link; it opens a searchable list, the current and the viewer's zone first. */
export function ZoneLink({ value, onChange }: { value: string; onChange: (tz: string) => void }) {
  const [open, setOpen] = useState(false);
  const items = useMemo(
    () => [...new Set([value, browserTimezone(), ...timezoneOptions(value)])].map((tz) => ({ id: tz, label: zoneText(tz) })),
    [value],
  );
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      <AriaButton className={classes.zoneLink} aria-label={`Timezone: ${zoneText(value)}`}>
        {zoneWords(value)}
        <IconChevronDown size={13} stroke={1.8} aria-hidden />
      </AriaButton>
      <Popover className={classes.zonePopover} placement="bottom start" offset={6}>
        <Dialog aria-label="Timezone" className={classes.zoneDialog}>
          <Autocomplete filter={zoneMatches}>
            <SearchField aria-label="Search timezones" autoFocus className={classes.zoneSearch}>
              <IconSearch size={15} stroke={1.8} aria-hidden />
              <Input placeholder="Search timezones" className={classes.zoneInput} />
            </SearchField>
            <ListBox
              aria-label="Timezones"
              items={items}
              selectionMode="single"
              selectedKeys={[value]}
              onSelectionChange={(keys) => {
                const next = [...keys][0];
                if (next !== undefined) onChange(String(next));
                setOpen(false);
              }}
              className={classes.zoneList}
              renderEmptyState={() => <div className={controls.listEmpty}>No timezone matches</div>}
            >
              {(item) => (
                <ListBoxItem id={item.id} textValue={item.label} className={controls.option}>
                  {({ isSelected }) => (
                    <>
                      <span className={controls.optionText}>{item.label}</span>
                      {isSelected ? <IconCheck size={16} stroke={2} className={controls.optionCheck} aria-hidden /> : null}
                    </>
                  )}
                </ListBoxItem>
              )}
            </ListBox>
          </Autocomplete>
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}

/** Create only: a new job starts paused when this is checked. */
export function StartOff({ isSelected, onChange, className }: { isSelected: boolean; onChange: (on: boolean) => void; className?: string }) {
  return (
    <Checkbox isSelected={isSelected} onChange={onChange} className={[classes.check, className].filter(Boolean).join(" ")}>
      {({ isSelected: on }) => (
        <>
          <span className={classes.box} aria-hidden>
            {on ? <IconCheck size={13} stroke={2.4} /> : null}
          </span>
          Start turned off
        </>
      )}
    </Checkbox>
  );
}
