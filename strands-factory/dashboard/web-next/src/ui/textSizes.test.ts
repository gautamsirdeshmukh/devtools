import { describe, expect, it } from "vitest";
import { STANDARD_SIZES, fitSize, fitSizes, sizeTokens } from "./textSizes";

describe("text sizes", () => {
  it("keeps each size in its range and on its step", () => {
    expect(fitSize("chat", 30)).toBe(22);
    expect(fitSize("chat", 14.6)).toBe(15);
    expect(fitSize("code", 12.3)).toBe(12.5);
    expect(fitSize("chatLeading", 1.62)).toBe(1.6);
    expect(fitSize("chatLeading", 1.3 + 7 * 0.05)).toBe(1.65);
    expect(fitSize("code", Number.NaN)).toBe(STANDARD_SIZES.code);
    expect(fitSizes(null)).toEqual(STANDARD_SIZES);
  });

  it("sets tokens only for sizes off the standard", () => {
    expect(sizeTokens(STANDARD_SIZES)).toEqual({});
    expect(sizeTokens({ ...STANDARD_SIZES, chat: 12, codeLeading: 1.7 })).toEqual({
      "--ui-chat-size": "12px",
      "--ui-chat-scale": "0.8",
      "--ui-code-leading": "1.7",
    });
  });
});
