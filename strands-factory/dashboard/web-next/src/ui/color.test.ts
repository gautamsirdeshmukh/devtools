import { describe, expect, it } from "vitest";
import { contrast, fromHsl, hueGap, legible, parseColor, parseHex, rgb, textOn, toCss, toHex, toHsl } from "./color";

describe("color", () => {
  it("parses the forms tokens.css uses", () => {
    expect(toHex(parseColor("#fff")!)).toBe("#ffffff");
    expect(toCss(parseColor("rgba(23, 40, 26, 0.05)")!)).toBe("rgba(23, 40, 26, 0.05)");
    // oklch(0.627955 0.257627 29.2339) is sRGB red.
    expect(toHex(parseColor("oklch(0.627955 0.257627 29.2339)")!)).toBe("#ff0000");
    expect(parseColor("oklch(0.56 0.13 142 / 0.35)")!.a).toBeCloseTo(0.35);
    expect(parseColor("blue")).toBeNull();
    expect(parseHex("#3fc48")).toBeNull();
  });

  it("measures WCAG contrast", () => {
    expect(contrast(rgb(0x000000), rgb(0xffffff))).toBeCloseTo(21);
    expect(contrast(rgb(0x777777), rgb(0xffffff))).toBeCloseTo(4.48, 2);
  });

  it("round-trips HSL", () => {
    for (const hex of [0x000000, 0xffffff, 0x808080, 0xff0000, 0x3fc483, 0xc4432f]) {
      const [h, s, l] = toHsl(rgb(hex));
      expect(toHex(fromHsl(h, s, l))).toBe(toHex(rgb(hex)));
    }
    expect(hueGap(350, 10)).toBe(20);
  });

  it("moves a color only as far as it must to read", () => {
    const white = rgb(0xffffff);
    expect(toHex(legible(rgb(0x15804c), [white], 4.5, false))).toBe("#15804c");
    const fitted = legible(rgb(0xfff176), [white], 4.5, false);
    expect(contrast(fitted, white)).toBeGreaterThanOrEqual(4.5);
    expect(contrast(fitted, white)).toBeLessThan(4.7);
    expect(toHex(textOn(rgb(0x0969da)))).toBe("#ffffff");
    expect(contrast(textOn(rgb(0x88c0d0)), rgb(0x88c0d0))).toBeGreaterThanOrEqual(4.5);
  });
});
