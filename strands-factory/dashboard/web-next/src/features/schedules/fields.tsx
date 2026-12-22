/**
 * The schedule form's own controls, on React Aria Components: a choice drawn as a pill (the When
 * sentence) or a small chip (the prompt box), a time typed into a field with suggestions, the
 * timezone and end date as quiet pills, and the people a DM job reaches with their searchable picker.
 */
import { useEffect, useMemo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import {
  Autocomplete,
  Button as AriaButton,
  ComboBox,
  Dialog,
  DialogTrigger,
  Input,
  ListBox,
  ListBoxItem,
  Popover,
  SearchField,
  Select,
  SelectValue,
  type Selection,
} from "react-aria-components";
import { IconCheck, IconChevronDown, IconClock, IconPlus, IconSearch, IconX } from "@tabler/icons-react";
import type { ScheduleRecipient } from "../../api/types";
import { useIsPhone } from "../../lib/useIsPhone";
import { Sheet } from "../../ui";
import controls from "../../ui/controls.module.css";
import { clockLabel, clockSuggestions, endWords, parseClock } from "./draft";
import { zoneWords } from "./runs";
import { browserTimezone, timezoneOptions } from "./schedule";
import classes from "./form.module.css";

/** The most people one DM job reaches (the API's limit). */
const MAX_PEOPLE = 10;

const PILL_CLASS = { pill: classes.pill, strong: `${classes.pill} ${classes.pillStrong}`, chip: classes.chipPick } as const;

/** One choice from a short list: a pill in the When sentence ("Every weekday ⌄"), or a chip in the prompt box. */
export function PillSelect<T extends string>({
  label,
  value,
  onChange,
  options,
  icon,
  variant = "pill",
  isInvalid,
}: {
  label: string;
  value: T;
  onChange: (v: T) => void;
  options: readonly { id: T; label: string }[];
  icon?: ReactNode;
  variant?: keyof typeof PILL_CLASS;
  isInvalid?: boolean;
}) {
  return (
    <Select aria-label={label} selectedKey={value} onSelectionChange={(k) => k !== null && onChange(String(k) as T)} isInvalid={isInvalid}>
      <AriaButton className={PILL_CLASS[variant]}>
        {icon}
        <SelectValue className={classes.pillValue} />
        <IconChevronDown size={14} stroke={1.8} aria-hidden className={classes.pillChevron} />
      </AriaButton>
      <Popover className={controls.listPopover} placement="bottom start" offset={6}>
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

/**
 * A time of day typed as people write it ("9:30 am", "930", "21:30"), with a few suggestions for
 * what is typed. It commits on blur, Enter or a pick; text that isn't a time commits as "", which
 * the form reports.
 */
export function TimeField({
  value,
  onChange,
  label = "Time",
  isInvalid,
  describedBy,
}: {
  /** "HH:MM" (or "HH:MM:SS"), "" when the typed text isn't a time. */
  value: string;
  onChange: (hhmm: string) => void;
  label?: string;
  isInvalid?: boolean;
  describedBy?: string;
}) {
  const [text, setText] = useState(() => (value ? clockLabel(value) : ""));
  // Enter and blur commit after React Aria applies a picked suggestion, so they read the latest text.
  const latest = useRef(text);
  const pill = useRef<HTMLDivElement>(null);
  const type = (t: string) => {
    latest.current = t;
    setText(t);
  };
  const current = value.slice(0, 5);
  useEffect(() => {
    // A time set from outside (a reload, a copied job) replaces the text; a typed one that didn't parse stays.
    if (value && parseClock(latest.current) !== value.slice(0, 5)) type(clockLabel(value));
  }, [value]);
  const items = useMemo(() => clockSuggestions(text, value).map((t) => ({ id: t, label: clockLabel(t) })), [text, value]);
  const commit = () => {
    const parsed = parseClock(latest.current);
    if (parsed) type(clockLabel(parsed));
    if ((parsed ?? "") !== current) onChange(parsed ?? "");
  };
  return (
    <ComboBox
      aria-label={label}
      inputValue={text}
      onInputChange={type}
      items={items}
      selectedKey={current || null}
      onSelectionChange={(k) => {
        if (k === null) return;
        type(clockLabel(String(k)));
        if (String(k) !== current) onChange(String(k));
      }}
      allowsCustomValue
      menuTrigger="focus"
      isInvalid={isInvalid || !value}
      className={classes.timeCombo}
    >
      <div ref={pill} className={`${classes.pill} ${classes.timePill}`}>
        <IconClock size={15} stroke={1.8} aria-hidden />
        <Input
          className={classes.timeInput}
          aria-describedby={describedBy}
          size={8}
          spellCheck={false}
          autoCorrect="off"
          onPointerDown={(e) => {
            // A first press selects the time so typing replaces it; focus moving to and from the
            // suggestions must not select again mid-typing, so this is not done on focus.
            const input = e.currentTarget;
            if (document.activeElement !== input) requestAnimationFrame(() => input.select());
          }}
          onBlur={() => setTimeout(commit)}
          onKeyDown={(e) => {
            if (e.key !== "Enter") return;
            // Enter sets the time; it never submits the form from here.
            e.preventDefault();
            setTimeout(commit);
          }}
        />
        <AriaButton className={classes.timeButton} aria-label="Suggested times">
          <IconChevronDown size={14} stroke={1.8} aria-hidden />
        </AriaButton>
      </div>
      <Popover triggerRef={pill} className={controls.listPopover} placement="bottom start" offset={6}>
        <ListBox className={controls.listBox} renderEmptyState={() => <div className={controls.listEmpty}>Type a time, like 9:30 AM</div>}>
          {(item: { id: string; label: string }) => (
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
      </Popover>
    </ComboBox>
  );
}

/** `America/New_York` → `America/New York`: what the list shows and filters on. */
const zoneText = (tz: string) => tz.replace(/_/g, " ");
const zoneMatches = (text: string, input: string) => text.toLowerCase().includes(input.trim().toLowerCase().replace(/_/g, " "));

/** The job's timezone as a quiet pill; it opens a searchable list, the current and the viewer's zone first. */
export function ZoneLink({ value, onChange }: { value: string; onChange: (tz: string) => void }) {
  const [open, setOpen] = useState(false);
  const items = useMemo(
    () => [...new Set([value, browserTimezone(), ...timezoneOptions(value)])].map((tz) => ({ id: tz, label: zoneText(tz) })),
    [value],
  );
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      <AriaButton className={classes.quiet} aria-label={`Timezone: ${zoneText(value)}`}>
        {zoneWords(value)}
        <IconChevronDown size={14} stroke={1.8} aria-hidden />
      </AriaButton>
      <Popover className={classes.panel} placement="bottom start" offset={6}>
        <Dialog aria-label="Timezone" className={classes.panelDialog}>
          <Autocomplete filter={zoneMatches}>
            <SearchField aria-label="Search timezones" autoFocus className={classes.search}>
              <IconSearch size={15} stroke={1.8} aria-hidden />
              <Input placeholder="Search timezones" className={classes.searchInput} />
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
              className={classes.panelList}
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

/** The last day a recurring job runs, as a quiet pill: "Latest allowed" or a date picked in its panel. */
export function EndDate({ value, onChange, min, isInvalid }: { value: string; onChange: (date: string) => void; min: string; isInvalid?: boolean }) {
  const [open, setOpen] = useState(false);
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      <AriaButton className={`${classes.quiet} ${isInvalid ? classes.quietBad : ""}`} aria-label={`Ends: ${endWords(value)}`}>
        {endWords(value)}
        <IconChevronDown size={14} stroke={1.8} aria-hidden />
      </AriaButton>
      <Popover className={`${classes.panel} ${classes.endPanel}`} placement="bottom start" offset={6}>
        <Dialog aria-label="Ends" className={classes.panelDialog}>
          <div className={classes.endBody}>
            <AriaButton
              className={classes.endOption}
              onPress={() => {
                onChange("");
                setOpen(false);
              }}
            >
              <span>{endWords("")}</span>
              {value ? null : <IconCheck size={16} stroke={2} aria-hidden />}
            </AriaButton>
            <label className={classes.endPick}>
              <span>Last day</span>
              <input type="date" min={min} value={value} onChange={(e) => onChange(e.target.value)} className={classes.endInput} />
            </label>
          </div>
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}

/** A stable hue for someone's initial, from their id. */
function hueOf(id: string): number {
  let h = 0;
  for (const c of id) h = (h * 31 + c.charCodeAt(0)) % 360;
  return h;
}

function Avatar({ id, name, size = 22 }: { id: string; name: string; size?: number }) {
  const style = { "--hue": hueOf(id), width: size, height: size } as CSSProperties;
  return (
    <span className={classes.avatar} style={style} aria-hidden>
      {name.trim().charAt(0).toUpperCase() || "?"}
    </span>
  );
}

/** The people a DM job reaches, as removable chips, and "Add person" opening the team's searchable list. */
export function People({
  people,
  recipients,
  onChange,
}: {
  people: string[];
  recipients: ScheduleRecipient[];
  onChange: (people: string[]) => void;
}) {
  const byId = new Map(recipients.map((r) => [r.person_id, r]));
  return (
    <div className={classes.people} role="group" aria-label="People to DM">
      {people.map((id) => {
        const who = byId.get(id);
        const name = who?.name ?? id;
        return (
          <span key={id} className={classes.person}>
            <Avatar id={id} name={name} />
            <span className={classes.personName}>
              {name}
              {who?.you ? <small>you</small> : null}
            </span>
            <AriaButton className={classes.personRemove} aria-label={`Remove ${name}`} onPress={() => onChange(people.filter((p) => p !== id))}>
              <IconX size={13} stroke={2} aria-hidden />
            </AriaButton>
          </span>
        );
      })}
      <AddPerson people={people} recipients={recipients} onChange={onChange} />
    </div>
  );
}

const nameMatches = (text: string, input: string) => text.toLowerCase().includes(input.trim().toLowerCase());

function AddPerson({ people, recipients, onChange }: { people: string[]; recipients: ScheduleRecipient[]; onChange: (people: string[]) => void }) {
  const phone = useIsPhone();
  const [open, setOpen] = useState(false);
  const full = people.length >= MAX_PEOPLE;
  // People stay in the order they were added; a pick goes last.
  const pick = (keys: Selection) => {
    if (keys === "all") return;
    const next = new Set([...keys].map(String));
    onChange([...people.filter((p) => next.has(p)), ...[...next].filter((p) => !people.includes(p))]);
  };
  const list = (
    <Autocomplete filter={nameMatches}>
      <SearchField aria-label="Search the team" autoFocus={!phone} className={classes.search}>
        <IconSearch size={15} stroke={1.8} aria-hidden />
        <Input placeholder="Search the team" className={classes.searchInput} />
      </SearchField>
      <ListBox
        aria-label="People"
        items={recipients}
        selectionMode="multiple"
        selectedKeys={people}
        // Escape closes the panel; it must not unselect everyone.
        escapeKeyBehavior="none"
        disabledKeys={full ? recipients.filter((r) => !people.includes(r.person_id)).map((r) => r.person_id) : []}
        onSelectionChange={pick}
        className={classes.panelList}
        renderEmptyState={() => <div className={controls.listEmpty}>No one matches</div>}
      >
        {(r) => (
          <ListBoxItem id={r.person_id} textValue={r.name} className={`${controls.option} ${classes.personOption}`}>
            {({ isSelected }) => (
              <>
                <Avatar id={r.person_id} name={r.name} size={26} />
                <span className={controls.optionText}>
                  <span>
                    {r.name}
                    {r.you ? <small className={classes.youTag}>you</small> : null}
                  </span>
                </span>
                {isSelected ? <IconCheck size={16} stroke={2} className={controls.optionCheck} aria-hidden /> : null}
              </>
            )}
          </ListBoxItem>
        )}
      </ListBox>
    </Autocomplete>
  );
  const trigger = (
    <AriaButton className={classes.addPerson} onPress={phone ? () => setOpen(true) : undefined}>
      <IconPlus size={15} stroke={2} aria-hidden />
      Add person
    </AriaButton>
  );
  if (phone) {
    return (
      <>
        {trigger}
        <Sheet isOpen={open} onOpenChange={setOpen} title="Send a DM to">
          <div className={classes.sheetPeople}>{list}</div>
        </Sheet>
      </>
    );
  }
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      {trigger}
      <Popover className={classes.panel} placement="bottom start" offset={6}>
        <Dialog aria-label="Add person" className={classes.panelDialog}>
          {list}
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}
