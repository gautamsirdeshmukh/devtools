/**
 * The chat model and effort a user chose, persisted per browser (localStorage) and sent with each
 * turn. The model is free text; the effort is one of the slider's stops.
 *
 * The portal checks nothing else: the runtime hands the strings to the harness model resolution,
 * and the chat shows its refusal (dashboard/api handler.py `_chat_model`). The model suggestions
 * are examples, not a list of what is allowed.
 */

const STORAGE_KEY = "strandly.chatModel";

/** A chosen model and effort; `""` is the deployment's default for either. */
export interface ModelSelection {
  model: string;
  effort: string;
}

export const DEFAULT_SELECTION: ModelSelection = { model: "", effort: "" };

/**
 * Model strings the harness already runs: its default model and the subagent tiers' models
 * (harness core/constants.py `MODEL_TIERS`). Hints only; any harness model string may be typed.
 */
export const MODEL_SUGGESTIONS = [
  "bedrock/global.anthropic.claude-opus-5-5",
  "bedrock/global.anthropic.claude-fable-5-2",
  "bedrock/global.anthropic.claude-haiku-5-5",
];

/** The effort slider's stops, lowest first. `""` sends no effort: the model's own default. */
export const EFFORT_STOPS = [
  { effort: "", name: "Default" },
  { effort: "low", name: "Low" },
  { effort: "medium", name: "Medium" },
  { effort: "high", name: "High" },
  { effort: "xhigh", name: "Extra high" },
  { effort: "max", name: "Max" },
] as const;

// Other spellings, and the harness levels the slider has no stop for, mapped to the nearest stop.
// `auto` is the harness default, so it reads as Default; the levels below Low read as Low.
const EFFORT_ALIASES: Record<string, string> = {
  auto: "",
  default: "",
  off: "low",
  none: "low",
  minimal: "low",
  xlow: "low",
  extralow: "low",
  med: "medium",
  extrahigh: "xhigh",
  veryhigh: "xhigh",
  maximum: "max",
};

/** The stop index for an effort: its own stop, the nearest one for another level, else Default (0). */
export function effortStop(effort: string): number {
  const key = effort.trim().toLowerCase().replace(/[^a-z]/g, "");
  const known = EFFORT_STOPS.findIndex((s) => s.effort === key);
  if (known >= 0) return known;
  const alias = EFFORT_ALIASES[key];
  return alias === undefined ? 0 : EFFORT_STOPS.findIndex((s) => s.effort === alias);
}

/** The effort a stop sends; out-of-range or fractional indexes clamp to the nearest stop. */
export function effortAtStop(index: number): string {
  const i = Math.min(EFFORT_STOPS.length - 1, Math.max(0, Math.round(Number.isFinite(index) ? index : 0)));
  return EFFORT_STOPS[i].effort;
}

/** The saved selection, or the default when nothing (or nothing readable) is saved. */
export function loadModelSelection(): ModelSelection {
  let raw: unknown;
  try {
    raw = JSON.parse(localStorage.getItem(STORAGE_KEY) ?? "null");
  } catch {
    return DEFAULT_SELECTION;
  }
  if (!raw || typeof raw !== "object") return DEFAULT_SELECTION;
  const { model, effort } = raw as { model?: unknown; effort?: unknown };
  return {
    model: typeof model === "string" ? model.trim() : "",
    effort: typeof effort === "string" ? effortAtStop(effortStop(effort)) : "",
  };
}

export function saveModelSelection(selection: ModelSelection): void {
  try {
    if (selection.model.trim() || selection.effort.trim()) {
      localStorage.setItem(STORAGE_KEY, JSON.stringify(selection));
    } else {
      localStorage.removeItem(STORAGE_KEY);
    }
  } catch {
    // storage unavailable: the choice holds for this page only
  }
}

/** What a turn sends: each trimmed, non-empty field; nothing for the default. */
export function selectionForTurn(selection: ModelSelection): { model?: string; effort?: string } {
  const model = selection.model.trim();
  const effort = selection.effort.trim();
  return { ...(model ? { model } : {}), ...(effort ? { effort } : {}) };
}

/** A model string without its provider prefix, for a compact label. */
export function modelLabel(id: string | undefined): string {
  if (!id) return "";
  return id.replace(/^[a-z-]+\//, "");
}
