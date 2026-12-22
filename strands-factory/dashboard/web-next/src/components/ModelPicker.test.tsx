import { renderToString } from "react-dom/server";
import { createElement, type FunctionComponent } from "react";
import { describe, expect, it, vi } from "vitest";
import { ModelPanel, ModelPicker, modelRows, RunModels, selectionLabel } from "./ModelPicker";
import { DEFAULT_SELECTION, MODEL_SUGGESTIONS } from "../lib/modelChoice";

const OPUS = "bedrock/global.anthropic.claude-opus-5-5";
const FABLE = "bedrock/global.anthropic.claude-fable-5-2";
const HAIKU = "bedrock/global.anthropic.claude-haiku-5-5";

function render<P extends object>(el: FunctionComponent<P>, props: P): string {
  return renderToString(createElement(el, props));
}

describe("model chip label", () => {
  it("names Claude models the way people say them, then the effort stop unless it is Default", () => {
    expect(selectionLabel(DEFAULT_SELECTION)).toBe("Model");
    expect(selectionLabel({ model: OPUS, effort: "high" })).toBe("Opus 5.5 · High");
    expect(selectionLabel({ model: OPUS, effort: "" })).toBe("Opus 5.5");
    expect(selectionLabel({ model: FABLE, effort: "medium" })).toBe("Fable 5.2 · Medium");
    expect(selectionLabel({ model: "", effort: "xhigh" })).toBe("Model · Extra high");
    expect(selectionLabel({ model: OPUS, effort: "x-high" })).toBe("Opus 5.5 · Extra high");
    expect(selectionLabel({ model: OPUS, effort: "whatever" })).toBe("Opus 5.5");
    expect(selectionLabel({ model: "openai/gpt-5", effort: "" })).toBe("gpt-5");
  });

  it("names the chip for assistive tech", () => {
    const html = render(ModelPicker, { selection: { model: OPUS, effort: "max" }, onChange: vi.fn() });
    expect(html).toContain('aria-label="Model and effort: Opus 5.5 · Max"');
  });
});

describe("model list", () => {
  const names = (rows: { name: string }[]) => rows.map((r) => r.name);

  it("lists Default, a chosen custom model and the suggestions by name, never by raw id", () => {
    const rows = modelRows("", "");
    expect(names(rows)).toEqual(["Default", "Opus 5.5", "Fable 5.2", "Haiku 5.5"]);
    expect(rows.map((r) => r.model)).toEqual(["", ...MODEL_SUGGESTIONS]);
    const custom = modelRows("ollama/llama3", "");
    expect(custom[1]).toMatchObject({ model: "ollama/llama3", name: "llama3", detail: "Custom" });
    expect(custom).toHaveLength(5);
  });

  it("narrows by name or id-like text, and offers typed text as a model id when nothing matches or it names a provider", () => {
    expect(names(modelRows("", "hai"))).toEqual(["Haiku 5.5"]);
    expect(names(modelRows("", "FABLE-5"))).toEqual(["Fable 5.2"]);
    expect(names(modelRows("", "default"))).toEqual(["Default"]);
    expect(names(modelRows("", "5.5"))).toEqual(["Opus 5.5", "Haiku 5.5"]);
    expect(names(modelRows("", OPUS))).toEqual(["Opus 5.5"]);
    expect(modelRows("", "ollama/llama3")).toEqual([expect.objectContaining({ model: "ollama/llama3", name: "Use “ollama/llama3”" })]);
    expect(modelRows("", " claude-sonnet-9 ")).toEqual([expect.objectContaining({ model: "claude-sonnet-9" })]);
    expect(modelRows("", "bedrock/global.anthropic").map((r) => r.model)).toEqual([...MODEL_SUGGESTIONS, "bedrock/global.anthropic"]);
  });
});

describe("model panel", () => {
  it("has a search field, the model list and one effort slider, and no effort text field", () => {
    const html = render(ModelPanel, { selection: { model: HAIKU, effort: "high" }, onChange: vi.fn(), phone: false, onDone: vi.fn() });
    expect(html).toContain('aria-label="Search models or enter a model id"');
    expect(html.match(/type="range"/g)).toHaveLength(1);
    expect(html).toContain('value="3"');
    for (const stop of ["Default", "Low", "Medium", "High", "Extra high", "Max"]) expect(html).toContain(`>${stop}<`);
    expect(html).not.toContain("Default effort");
    expect(html).not.toContain(`>${HAIKU}<`);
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
