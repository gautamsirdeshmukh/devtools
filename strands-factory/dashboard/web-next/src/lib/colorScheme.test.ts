import { describe, expect, it } from "vitest";
import { resolveScheme } from "./colorScheme";

describe("resolveScheme", () => {
  it("follows the system only for auto", () => {
    expect(resolveScheme("auto", "dark")).toBe("dark");
    expect(resolveScheme("auto", "light")).toBe("light");
    expect(resolveScheme("light", "dark")).toBe("light");
    expect(resolveScheme("dark", "light")).toBe("dark");
  });
});
