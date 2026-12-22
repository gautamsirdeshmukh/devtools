/**
 * Form controls the schedule form needs beyond the shared text field and segmented control: a
 * select, a searchable timezone picker and a weekday picker, on React Aria Components so they keep
 * its keyboard, focus and screen-reader behavior. They match the shared field's look.
 */
import { useMemo } from "react";
import {
  Button as AriaButton,
  ComboBox,
  Input,
  Label,
  ListBox,
  ListBoxItem,
  Popover,
  Select,
  SelectValue,
  Text,
  ToggleButton,
  ToggleButtonGroup,
} from "react-aria-components";
import { IconCheck, IconChevronDown } from "@tabler/icons-react";
import { WEEKDAYS, type Weekday } from "./schedule";
import classes from "./schedules.module.css";

export interface Option<T extends string> {
  id: T;
  label: string;
  description?: string;
}

function OptionItem({ id, label, description }: { id: string; label: string; description?: string }) {
  return (
    <ListBoxItem id={id} textValue={label} className={classes.option}>
      {({ isSelected }) => (
        <>
          <span className={classes.optionText}>
            <span>{label}</span>
            {description ? <small>{description}</small> : null}
          </span>
          {isSelected ? <IconCheck size={16} stroke={2} className={classes.optionCheck} aria-hidden /> : null}
        </>
      )}
    </ListBoxItem>
  );
}

/** One choice from a short list. */
export function SelectField<T extends string>({
  label,
  description,
  value,
  onChange,
  options,
}: {
  label: string;
  description?: string;
  value: T;
  onChange: (v: T) => void;
  options: readonly Option<T>[];
}) {
  return (
    <Select
      selectedKey={value}
      onSelectionChange={(k) => k !== null && onChange(String(k) as T)}
      className={classes.fieldBox}
    >
      <Label className={classes.label}>{label}</Label>
      <AriaButton className={classes.selectButton}>
        <SelectValue className={classes.selectValue} />
        <IconChevronDown size={16} stroke={1.8} aria-hidden />
      </AriaButton>
      {description ? (
        <Text slot="description" className={classes.description}>
          {description}
        </Text>
      ) : null}
      <Popover className={classes.popover} offset={6}>
        <ListBox className={classes.listBox}>
          {options.map((o) => (
            <OptionItem key={o.id} id={o.id} label={o.label} description={o.description} />
          ))}
        </ListBox>
      </Popover>
    </Select>
  );
}

/** `America/New_York` → `America/New York`: what the picker shows and filters on. */
const zoneText = (tz: string) => tz.replace(/_/g, " ");

/** A timezone, searchable by any part of its name. */
export function ZoneField({ label, value, onChange, zones }: { label: string; value: string; onChange: (tz: string) => void; zones: string[] }) {
  const items = useMemo(() => zones.map((tz) => ({ id: tz, text: zoneText(tz) })), [zones]);
  return (
    <ComboBox
      selectedKey={value}
      onSelectionChange={(k) => k !== null && onChange(String(k))}
      defaultItems={items}
      defaultFilter={(text, input) => text.toLowerCase().includes(input.trim().toLowerCase().replace(/_/g, " "))}
      menuTrigger="focus"
      allowsEmptyCollection
      className={classes.fieldBox}
    >
      <Label className={classes.label}>{label}</Label>
      <div className={classes.combo}>
        {/* Selecting the chosen zone on focus lets typing replace it; a search in progress is left alone. */}
        <Input
          className={classes.comboInput}
          autoCorrect="off"
          spellCheck={false}
          onFocus={(e) => e.currentTarget.value === zoneText(value) && e.currentTarget.select()}
        />
        <AriaButton className={classes.comboButton} aria-label="Show timezones">
          <IconChevronDown size={16} stroke={1.8} aria-hidden />
        </AriaButton>
      </div>
      <Popover className={classes.popover} offset={6}>
        <ListBox className={classes.listBox} renderEmptyState={() => <div className={classes.listEmpty}>No timezone matches</div>}>
          {(item: { id: string; text: string }) => <OptionItem id={item.id} label={item.text} />}
        </ListBox>
      </Popover>
    </ComboBox>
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
