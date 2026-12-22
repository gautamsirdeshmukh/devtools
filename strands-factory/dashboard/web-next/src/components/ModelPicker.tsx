/**
 * The composer's model chip ("Opus 5.5 · High"). It opens a panel (a popover on wide screens, a
 * bottom sheet on phones) with the models, a field that searches them or takes any harness model
 * id, and an effort slider whose leftmost stop sends no effort. Changes apply as they are made.
 */
import { useLayoutEffect, useRef, useState } from "react";
import { IconCheck, IconChevronDown, IconSearch } from "@tabler/icons-react";
import {
  Button as AriaButton,
  Autocomplete,
  Dialog,
  DialogTrigger,
  Input,
  Label,
  ListBox,
  ListBoxItem,
  Popover,
  SearchField,
  Slider,
  SliderOutput,
  SliderThumb,
  SliderTrack,
  type Selection,
} from "react-aria-components";
import type { SessionRun } from "../api/types";
import { useIsPhone } from "../features/chat/useIsPhone";
import { Sheet } from "../ui";
import { EFFORT_STOPS, MODEL_SUGGESTIONS, effortAtStop, effortStop, modelLabel, type ModelSelection } from "../lib/modelChoice";
import classes from "./ModelPicker.module.css";

// RAC collection keys must be non-empty: these stand for "" (the default) and a typed model id.
const DEFAULT_KEY = "__default";
const TYPED_KEY = "__typed";
const LAST_STOP = EFFORT_STOPS.length - 1;

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** A model string as people say it: `bedrock/global.anthropic.claude-opus-5-5` → `Opus 5.5`. */
export function friendlyModel(id: string): string {
  const bare = modelLabel(id.trim());
  const claude = /claude-([a-z]+)-(\d+)-(\d+)/i.exec(bare);
  return claude ? `${capitalize(claude[1].toLowerCase())} ${claude[2]}.${claude[3]}` : bare;
}

/** A recorded effort as a word: `medium` → `Medium`, `xhigh` → `Extra high`. */
export function friendlyEffort(effort: string): string {
  const e = effort.trim();
  return e.toLowerCase() === "xhigh" ? "Extra high" : capitalize(e);
}

/** What the chip says: the model (or "Default model"), then the effort stop unless it is Default. */
export function selectionLabel(selection: ModelSelection): string {
  const model = selection.model.trim() ? friendlyModel(selection.model) : "Default model";
  const stop = effortStop(selection.effort);
  return stop > 0 ? `${model} · ${EFFORT_STOPS[stop].name}` : model;
}

/** One row of the model list. */
export interface ModelRow {
  key: string;
  /** The model string the row selects; `""` is the default. */
  model: string;
  name: string;
  detail?: string;
}

/**
 * The model list for the current model and search text: Default, a chosen model that is not a
 * suggestion, then the suggestions, narrowed by the search (by name, or by id for id-like text). The
 * typed text is offered as a model id when nothing matches it or it names a provider (`provider/model`).
 */
export function modelRows(current: string, query: string): ModelRow[] {
  const chosen = current.trim();
  const rows: ModelRow[] = [{ key: DEFAULT_KEY, model: "", name: "Default", detail: "Your team's model" }];
  if (chosen && !MODEL_SUGGESTIONS.includes(chosen)) rows.push({ key: chosen, model: chosen, name: friendlyModel(chosen), detail: "Custom" });
  for (const m of MODEL_SUGGESTIONS) rows.push({ key: m, model: m, name: friendlyModel(m) });
  const q = query.trim();
  if (!q) return rows;
  const needle = q.toLowerCase();
  // Every suggested id shares its vendor prefix, so only id-like text (with / . : or -) searches ids.
  const idLike = /[/.:-]/.test(q);
  const found = rows.filter((r) => r.name.toLowerCase().includes(needle) || (idLike && r.model.toLowerCase().includes(needle)));
  const exact = rows.some((r) => r.model === q);
  if (!exact && (found.length === 0 || q.includes("/"))) found.push({ key: TYPED_KEY, model: q, name: `Use “${q}”`, detail: "Model id" });
  return found;
}

export function ModelPicker({
  selection,
  onChange,
  disabled,
  runs,
}: {
  selection: ModelSelection;
  onChange: (next: ModelSelection) => void;
  disabled?: boolean;
  /** The session's runs: the panel says which model the newest one used. */
  runs?: SessionRun[];
}) {
  const phone = useIsPhone();
  const [open, setOpen] = useState(false);
  const label = selectionLabel(selection);
  const chip = (
    <AriaButton
      className={classes.chip}
      isDisabled={disabled}
      aria-label={`Model and effort: ${label}`}
      onPress={phone ? () => setOpen(true) : undefined}
    >
      <span className={classes.chipText}>{label}</span>
      <IconChevronDown size={14} stroke={1.8} aria-hidden />
    </AriaButton>
  );
  const panel = (
    <ModelPanel selection={selection} onChange={onChange} runs={runs} phone={phone} onDone={() => setOpen(false)} />
  );

  if (phone) {
    return (
      <>
        {chip}
        <Sheet isOpen={open} onOpenChange={setOpen} title="Model and effort">
          {panel}
        </Sheet>
      </>
    );
  }
  return (
    <DialogTrigger isOpen={open} onOpenChange={setOpen}>
      {chip}
      <Popover placement="top start" offset={8} className={classes.popover}>
        <Dialog aria-label="Model and effort" className={classes.dialog}>
          {panel}
        </Dialog>
      </Popover>
    </DialogTrigger>
  );
}

/** The panel's content: the model list with its search, the effort slider, and a footnote. */
export function ModelPanel({
  selection,
  onChange,
  runs,
  phone,
  onDone,
}: {
  selection: ModelSelection;
  onChange: (next: ModelSelection) => void;
  runs?: SessionRun[];
  phone: boolean;
  onDone: () => void;
}) {
  const [query, setQuery] = useState("");
  const rows = modelRows(selection.model, query);
  const selectedKey = selection.model.trim() || DEFAULT_KEY;
  const pick = (keys: Selection) => {
    if (keys === "all") return;
    const row = rows.find((r) => r.key === [...keys][0]);
    if (!row) return;
    onChange({ ...selection, model: row.model });
    setQuery("");
  };

  return (
    <div className={classes.panel}>
      <section className={classes.section}>
        <div className={classes.head} aria-hidden>
          Model
        </div>
        <Autocomplete inputValue={query} onInputChange={setQuery}>
          <SearchField aria-label="Search models or enter a model id" className={classes.search} autoFocus={!phone}>
            <IconSearch size={16} stroke={1.8} aria-hidden />
            <Input
              className={classes.searchInput}
              placeholder="Search or enter a model id"
              spellCheck={false}
              autoCapitalize="none"
              autoCorrect="off"
            />
          </SearchField>
          <ListBox
            aria-label="Model"
            selectionMode="single"
            disallowEmptySelection
            selectedKeys={[selectedKey]}
            onSelectionChange={pick}
            className={classes.options}
          >
            {rows.map((r) => (
              <ListBoxItem key={r.key} id={r.key} textValue={r.name} className={classes.option}>
                <span className={classes.optionName}>{r.name}</span>
                {r.detail ? <span className={classes.optionDetail}>{r.detail}</span> : null}
                <IconCheck size={16} stroke={2.2} className={classes.check} aria-hidden />
              </ListBoxItem>
            ))}
          </ListBox>
        </Autocomplete>
      </section>
      <section className={classes.section}>
        <EffortSlider
          stop={effortStop(selection.effort)}
          onChange={(stop) => onChange({ ...selection, effort: effortAtStop(stop) })}
        />
      </section>
      <div className={classes.foot}>
        <span className={classes.footText}>
          {runs ? <RunModels runs={runs} /> : null}
          <span>Applies from your next message.</span>
        </span>
        {phone ? (
          <AriaButton className={classes.done} onPress={onDone}>
            Done
          </AriaButton>
        ) : null}
      </div>
    </div>
  );
}

/** Effort as one slider over the stops; screen readers hear the stop's name, not its index. */
function EffortSlider({ stop, onChange }: { stop: number; onChange: (stop: number) => void }) {
  const input = useRef<HTMLInputElement>(null);
  const name = EFFORT_STOPS[stop].name;
  // React Aria sets the range input's aria-valuetext to the formatted number with no override, so
  // the stop's name replaces it after each commit.
  useLayoutEffect(() => {
    input.current?.setAttribute("aria-valuetext", name);
  });

  return (
    <Slider
      minValue={0}
      maxValue={LAST_STOP}
      step={1}
      value={stop}
      onChange={(v) => onChange(Array.isArray(v) ? v[0] : v)}
      className={classes.slider}
    >
      <div className={classes.sliderHead}>
        <Label className={classes.head}>Effort</Label>
        <SliderOutput className={classes.output}>{name}</SliderOutput>
      </div>
      <SliderTrack className={classes.track}>
        <span className={classes.rail} aria-hidden>
          <span className={classes.fill} style={{ width: `${(stop / LAST_STOP) * 100}%` }} />
        </span>
        {EFFORT_STOPS.map((s, i) => (
          <span
            key={s.name}
            className={classes.stop}
            data-passed={i <= stop || undefined}
            data-current={i === stop || undefined}
            style={{ left: `${(i / LAST_STOP) * 100}%` }}
            aria-hidden
          >
            <span className={classes.tick} />
            <span className={classes.stopName}>{s.name}</span>
          </span>
        ))}
        <SliderThumb className={classes.thumb} inputRef={input} />
      </SliderTrack>
    </Slider>
  );
}

/** The model of the session's newest run, with every run's in its hover text. Nothing without one. */
export function RunModels({ runs }: { runs: SessionRun[] }) {
  const recorded = runs.filter((r) => r.model);
  const last = recorded[recorded.length - 1];
  if (!last) return null;
  const describe = (r: SessionRun) => `${friendlyModel(r.model ?? "")}${r.effort ? ` · ${friendlyEffort(r.effort)}` : ""}`;
  const lines = recorded.map((r) => `${r.startedAt ? new Date(r.startedAt).toLocaleString() + ": " : ""}${describe(r)}`);
  return (
    <span className={classes.runs} title={lines.join("\n")}>
      Last run: {describe(last)}
    </span>
  );
}
