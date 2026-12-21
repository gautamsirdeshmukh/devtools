import { describe, expect, it } from "vitest";
import { friendlyEffort, friendlyModel, selectionLabel } from "./ModelPicker";

describe("model chip label", () => {
  it("names Claude models the way people say them", () => {
    expect(friendlyModel("bedrock/global.anthropic.claude-opus-5-5")).toBe("Opus 5.5");
    expect(friendlyModel("bedrock/global.anthropic.claude-haiku-5-5")).toBe("Haiku 5.5");
    expect(friendlyModel("openai/gpt-5")).toBe("gpt-5");
  });

  it("shows the effort only when one is chosen", () => {
    expect(selectionLabel({ model: "", effort: "" })).toBe("Default model");
    expect(selectionLabel({ model: "bedrock/global.anthropic.claude-fable-5-2", effort: "medium" })).toBe("Fable 5.2 · Medium");
    expect(selectionLabel({ model: "", effort: "xhigh" })).toBe("Default model · Extra high");
    expect(friendlyEffort(" low ")).toBe("Low");
  });
});
