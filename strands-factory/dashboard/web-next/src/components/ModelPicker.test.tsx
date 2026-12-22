import { renderToString } from "react-dom/server";
import { createElement, type FunctionComponent } from "react";
import { describe, expect, it, vi } from "vitest";
import { friendlyEffort, friendlyModel, ModelPanel, ModelPicker, modelRows, RunModels, selectionLabel } from "./ModelPicker";
import { DEFAULT_SELECTION, MODEL_SUGGESTIONS } from "../lib/modelChoice";

const OPUS = "bedrock/global.anthropic.claude-opus-5-5";
const FABLE = "bedrock/global.anthropic.claude-fable-5-2";
const HAIKU = "bedrock/global.anthropic.claude-haiku-5-5";

function render<P extends object>(el: FunctionComponent<P>, props: P): string {
  return renderToString(createElement(el, props));
}

describe("model chip label", () => {
  it("names Claude models the way people say them", () => {
    expect(friendlyModel(OPUS)).toBe("Opus 5.5");
    expect(friendlyModel(HAIKU)).toBe("Haiku 5.5");
    expect(friendlyModel("openai/gpt-5")).toBe("gpt-5");
  });

  it("adds the effort stop beside the model, and nothing for Default", () => {
    expect(selectionLabel(DEFAULT_SELECTION)).toBe("Default model");
    expect(selectionLabel({ model: OPUS, effort: "high" })).toBe("Opus 5.5 · High");
    expect(selectionLabel({ model: OPUS, effort: "" })).toBe("Opus 5.5");
    expect(selectionLabel({ model: FABLE, effort: "medium" })).toBe("Fable 5.2 · Medium");
    expect(selectionLabel({ model: "", effort: "xhigh" })).toBe("Default model · Extra high");
  });

  it("labels an effort the way the slider reads it", () => {
    expect(selectionLabel({ model: OPUS, effort: "x-high" })).toBe("Opus 5.5 · Extra high");
    expect(selectionLabel({ model: OPUS, effort: "auto" })).toBe("Opus 5.5");
    expect(selectionLabel({ model: OPUS, effort: "whatever" })).toBe("Opus 5.5");
    expect(friendlyEffort(" low ")).toBe("Low");
    expect(friendlyEffort("xhigh")).toBe("Extra high");
  });

  it("names the chip for assistive tech and honors disabled", () => {
    const html = render(ModelPicker, { selection: { model: OPUS, effort: "max" }, onChange: vi.fn() });
    expect(html).toContain('aria-label="Model and effort: Opus 5.5 · Max"');
    expect(html).toContain(">Opus 5.5 · Max<");
    const off = render(ModelPicker, { selection: DEFAULT_SELECTION, onChange: vi.fn(), disabled: true });
    expect(off).toContain("disabled");
  });
});

describe("model list", () => {
  const names = (rows: { name: string }[]) => rows.map((r) => r.name);

  it("lists Default and the suggestions by name, never by raw id", () => {
    const rows = modelRows("", "");
    expect(names(rows)).toEqual(["Default", "Opus 5.5", "Fable 5.2", "Haiku 5.5"]);
    expect(rows.map((r) => r.model)).toEqual(["", ...MODEL_SUGGESTIONS]);
  });

  it("keeps a chosen custom model in the list", () => {
    const rows = modelRows("ollama/llama3", "");
    expect(rows[1]).toMatchObject({ model: "ollama/llama3", name: "llama3", detail: "Custom" });
    expect(rows).toHaveLength(5);
  });

  it("narrows by name or id", () => {
    expect(names(modelRows("", "hai"))).toEqual(["Haiku 5.5"]);
    expect(names(modelRows("", "FABLE-5"))).toEqual(["Fable 5.2"]);
    expect(names(modelRows("", "default"))).toEqual(["Default"]);
  });

  it("offers typed text as a model id when nothing matches or it names a provider", () => {
    expect(modelRows("", "ollama/llama3")).toEqual([expect.objectContaining({ model: "ollama/llama3", name: "Use “ollama/llama3”" })]);
    expect(modelRows("", " claude-sonnet-9 ")).toEqual([expect.objectContaining({ model: "claude-sonnet-9" })]);
    const partial = modelRows("", "bedrock/global.anthropic");
    expect(partial.map((r) => r.model)).toEqual([...MODEL_SUGGESTIONS, "bedrock/global.anthropic"]);
    expect(names(modelRows("", OPUS))).toEqual(["Opus 5.5"]);
    expect(names(modelRows("", "op"))).toEqual(["Opus 5.5"]);
    expect(names(modelRows("", "5.5"))).toEqual(["Opus 5.5", "Haiku 5.5"]);
  });
});

describe("model panel", () => {
  it("has a search field, the model list and one effort slider, and no effort text field", () => {
    const html = render(ModelPanel, { selection: { model: HAIKU, effort: "high" }, onChange: vi.fn(), phone: false, onDone: vi.fn() });
    expect(html).toContain('aria-label="Search models or enter a model id"');
    expect(html).toContain('placeholder="Search or enter a model id"');
    expect(html.match(/type="range"/g)).toHaveLength(1);
    expect(html).toContain('min="0"');
    expect(html).toContain('max="5"');
    expect(html).toContain('value="3"');
    for (const stop of ["Default", "Low", "Medium", "High", "Extra high", "Max"]) expect(html).toContain(`>${stop}<`);
    expect(html).not.toContain("Default effort");
    expect(html).not.toContain(`>${HAIKU}<`);
  });

  it("shows Done only in the phone sheet", () => {
    const props = { selection: DEFAULT_SELECTION, onChange: vi.fn(), onDone: vi.fn() };
    expect(render(ModelPanel, { ...props, phone: false })).not.toContain(">Done<");
    expect(render(ModelPanel, { ...props, phone: true })).toContain(">Done<");
  });
});

describe("run models", () => {
  it("names the newest run's model and effort, and nothing without one", () => {
    const html = render(RunModels, {
      runs: [
        { taskId: "t1", model: OPUS, effort: "medium" },
        { taskId: "t2", model: HAIKU, effort: "off" },
      ],
    });
    expect(html).toMatch(/Last run: (<!-- -->)?Haiku 5.5 · Off/);
    expect(render(RunModels, { runs: [{ taskId: "t1" }] })).not.toContain("Last run");
  });
});
