/**
 * The composer's model chip ("Opus 5.5 · Medium"). It opens a panel to pick a suggested model or
 * type any harness model string, and to pick or type an effort; empty runs the deployment's
 * default. The panel is a native popover: it stays in the document while hidden, closes on an
 * outside click or Escape, and is a bottom sheet on phones.
 */
import { useId, useRef, type ToggleEvent } from "react";
import { IconCheck, IconChevronDown } from "@tabler/icons-react";
import { Input, ListBox, ListBoxItem, TextField, ToggleButton, ToggleButtonGroup, type Selection } from "react-aria-components";
import type { SessionRun } from "../api/types";
import { EFFORT_SUGGESTIONS, MODEL_SUGGESTIONS, modelLabel, type ModelSelection } from "../lib/modelChoice";
import classes from "./ModelPicker.module.css";

const PHONE = "(max-width: 767.98px)";
// RAC collection keys must be non-empty; this one stands for "" (the deployment's default).
const DEFAULT_KEY = "__default";
const PANEL_WIDTH = 320;

const capitalize = (s: string) => s.charAt(0).toUpperCase() + s.slice(1);

/** A model string as people say it: `bedrock/global.anthropic.claude-opus-5-5` → `Opus 5.5`. */
export function friendlyModel(id: string): string {
  const bare = modelLabel(id.trim());
  const claude = /claude-([a-z]+)-(\d+)-(\d+)/i.exec(bare);
  return claude ? `${capitalize(claude[1].toLowerCase())} ${claude[2]}.${claude[3]}` : bare;
}

/** An effort as a chip word: `medium` → `Medium`, `xhigh` → `Extra high`. */
export function friendlyEffort(effort: string): string {
  const e = effort.trim();
  return e.toLowerCase() === "xhigh" ? "Extra high" : capitalize(e);
}

/** What the chip says: the model (or "Default model") and the effort when one is chosen. */
export function selectionLabel(selection: ModelSelection): string {
  const model = selection.model.trim() ? friendlyModel(selection.model) : "Default model";
  return selection.effort.trim() ? `${model} · ${friendlyEffort(selection.effort)}` : model;
}

const single = (keys: Selection): string | null => {
  if (keys === "all") return null;
  const first = [...keys][0];
  return first === undefined ? null : String(first);
};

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
  const panelId = `model-${useId().replace(/[^a-zA-Z0-9_-]/g, "")}`;
  const trigger = useRef<HTMLButtonElement>(null);
  const panel = useRef<HTMLDivElement>(null);
  const model = selection.model.trim();
  const effort = selection.effort.trim();
  const modelKey = model ? (MODEL_SUGGESTIONS.includes(model) ? model : null) : DEFAULT_KEY;
  const effortKey = effort ? (EFFORT_SUGGESTIONS.includes(effort) ? effort : null) : DEFAULT_KEY;

  // Place the panel by the chip before it shows: above it in the lower half of the window (the
  // chat composer), below it otherwise. Phones get the bottom sheet from CSS instead.
  const place = (e: ToggleEvent<HTMLDivElement>) => {
    const el = panel.current;
    const anchor = trigger.current;
    if (e.newState !== "open" || !el || !anchor) return;
    const phone = window.matchMedia(PHONE).matches;
    const r = anchor.getBoundingClientRect();
    const up = r.top > window.innerHeight / 2;
    el.style.left = phone ? "" : `${Math.max(8, Math.min(r.left - 6, window.innerWidth - PANEL_WIDTH - 8))}px`;
    el.style.top = phone || up ? "" : `${r.bottom + 8}px`;
    el.style.bottom = phone || !up ? "" : `${window.innerHeight - r.top + 8}px`;
    el.style.maxHeight = phone ? "" : `${(up ? r.top : window.innerHeight - r.bottom) - 24}px`;
  };
  const focusInside = (e: ToggleEvent<HTMLDivElement>) => {
    if (e.newState !== "open") return;
    // A phone keeps its keyboard down until the user taps the field.
    const target = window.matchMedia(PHONE).matches ? panel.current : panel.current?.querySelector("input");
    target?.focus();
  };

  return (
    <>
      <button
        ref={trigger}
        type="button"
        className={classes.chip}
        popoverTarget={panelId}
        disabled={disabled}
        aria-haspopup="dialog"
        title="Model and effort"
      >
        <span className={classes.chipText}>{selectionLabel(selection)}</span>
        <IconChevronDown size={14} stroke={1.8} aria-hidden />
      </button>
      <div
        ref={panel}
        id={panelId}
        popover="auto"
        className={classes.panel}
        role="dialog"
        aria-label="Model and effort"
        tabIndex={-1}
        onBeforeToggle={place}
        onToggle={focusInside}
      >
        <div className={classes.grab} aria-hidden />
        <section className={classes.section}>
          <div className={classes.head}>Model</div>
          <TextField
            aria-label="Model"
            value={selection.model}
            onChange={(next) => onChange({ ...selection, model: next })}
            className={classes.field}
          >
            <Input className={classes.input} placeholder="Default model" spellCheck={false} autoCapitalize="none" autoCorrect="off" />
          </TextField>
          <ListBox
            aria-label="Suggested models"
            selectionMode="single"
            selectedKeys={modelKey ? [modelKey] : []}
            onSelectionChange={(keys) => {
              const key = single(keys);
              if (key !== null) onChange({ ...selection, model: key === DEFAULT_KEY ? "" : key });
            }}
            className={classes.options}
          >
            <ListBoxItem id={DEFAULT_KEY} textValue="Default" className={classes.option}>
              <span className={classes.optionText}>
                <b>Default</b>
                <small>The deployment's model</small>
              </span>
              <IconCheck size={16} stroke={2.2} className={classes.check} aria-hidden />
            </ListBoxItem>
            {MODEL_SUGGESTIONS.map((m) => (
              <ListBoxItem key={m} id={m} textValue={friendlyModel(m)} className={classes.option}>
                <span className={classes.optionText}>
                  <b>{friendlyModel(m)}</b>
                  <small className={classes.mono}>{m}</small>
                </span>
                <IconCheck size={16} stroke={2.2} className={classes.check} aria-hidden />
              </ListBoxItem>
            ))}
          </ListBox>
        </section>
        <section className={classes.section}>
          <div className={classes.head}>Effort</div>
          <TextField
            aria-label="Effort"
            value={selection.effort}
            onChange={(next) => onChange({ ...selection, effort: next })}
            className={classes.field}
          >
            <Input className={classes.input} placeholder="Default effort" spellCheck={false} autoCapitalize="none" autoCorrect="off" />
          </TextField>
          <ToggleButtonGroup
            aria-label="Suggested efforts"
            selectionMode="single"
            selectedKeys={effortKey ? [effortKey] : []}
            onSelectionChange={(keys) => {
              const key = single(keys);
              if (key !== null) onChange({ ...selection, effort: key === DEFAULT_KEY ? "" : key });
            }}
            className={classes.efforts}
          >
            <ToggleButton id={DEFAULT_KEY} className={classes.effort}>
              Default
            </ToggleButton>
            {EFFORT_SUGGESTIONS.map((e) => (
              <ToggleButton key={e} id={e} className={classes.effort}>
                {friendlyEffort(e)}
              </ToggleButton>
            ))}
          </ToggleButtonGroup>
        </section>
        <footer className={classes.foot}>
          <span className={classes.footText}>
            {runs ? <RunModels runs={runs} /> : null}
            <span>Applies from your next message.</span>
          </span>
          <button type="button" className={classes.done} popoverTarget={panelId} popoverTargetAction="hide">
            Done
          </button>
        </footer>
      </div>
    </>
  );
}

/** The model of the session's newest run, with every run's in its hover text. Nothing without one. */
export function RunModels({ runs }: { runs: SessionRun[] }) {
  const recorded = runs.filter((r) => r.model);
  const last = recorded[recorded.length - 1];
  if (!last) return null;
  const describe = (r: SessionRun) => `${modelLabel(r.model)}${r.effort ? ` · ${r.effort}` : ""}`;
  const lines = recorded.map((r) => `${r.startedAt ? new Date(r.startedAt).toLocaleString() + ": " : ""}${describe(r)}`);
  return (
    <span className={classes.runs} title={lines.join("\n")} aria-label={`Last run: ${describe(last)}`} tabIndex={0}>
      Last run: {describe(last)}
    </span>
  );
}
