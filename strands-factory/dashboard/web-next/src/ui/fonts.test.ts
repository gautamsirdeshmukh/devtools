import { describe, expect, it } from "vitest";
import { cleanFamily, familyChoice, familyOf, fontLabel, fontStack, parseFontChoice } from "./fonts";

describe("font choices", () => {
  it("parses stored choices, falling back to System", () => {
    expect(parseFontChoice("lato", "interface")).toBe("lato");
    expect(parseFontChoice("lato", "code")).toBe("system");
    expect(parseFontChoice("menlo", "code")).toBe("menlo");
    expect(parseFontChoice("family:Inter", "interface")).toBe("family:Inter");
    expect(parseFontChoice("family:", "interface")).toBe("system");
    expect(parseFontChoice(3, "code")).toBe("system");
  });

  it("turns a typed family into a quick choice when it is one", () => {
    expect(familyChoice("maple mono", "code")).toBe("maple");
    expect(familyChoice(" JetBrains   Mono ", "code")).toBe("family:JetBrains Mono");
    expect(familyOf("family:JetBrains Mono")).toBe("JetBrains Mono");
    expect(fontLabel("family:Inter", "interface")).toBe("Inter");
    expect(fontLabel("maple", "code")).toBe("Maple Mono");
  });

  it("never lets a family name break out of its CSS value", () => {
    expect(cleanFamily('Evil"; } body { color: red')).toBe("Evil body color: red");
    expect(cleanFamily("x".repeat(100))).toHaveLength(64);
  });

  it("puts the chosen family before the system stack", () => {
    expect(fontStack("system", "interface")).toBeNull();
    expect(fontStack("maple", "code")).toMatch(/^"Maple Mono", ui-monospace/);
    expect(fontStack("family:Inter", "interface")).toMatch(/^"Inter", -apple-system/);
  });
});
