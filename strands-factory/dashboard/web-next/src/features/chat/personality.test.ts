import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  initialPersonality,
  isPersonalityId,
  latestRunPersonality,
  storedPersonality,
  storePersonality,
} from "./personality";

function memoryStorage(): Storage {
  const data = new Map<string, string>();
  return {
    get length() {
      return data.size;
    },
    clear: () => data.clear(),
    getItem: (k: string) => data.get(k) ?? null,
    key: (i: number) => [...data.keys()][i] ?? null,
    removeItem: (k: string) => void data.delete(k),
    setItem: (k: string, v: string) => void data.set(k, String(v)),
  };
}

beforeEach(() => vi.stubGlobal("localStorage", memoryStorage()));
afterEach(() => vi.unstubAllGlobals());

describe("personality ids", () => {
  it("knows the presets only", () => {
    expect(isPersonalityId("chill")).toBe(true);
    expect(isPersonalityId("strandly")).toBe(true);
    expect(isPersonalityId("pirate")).toBe(false);
    expect(isPersonalityId(undefined)).toBe(false);
  });

  it("reads the newest run's voice, the default when it recorded none", () => {
    expect(latestRunPersonality([])).toBeNull();
    expect(latestRunPersonality(undefined)).toBeNull();
    expect(latestRunPersonality([{ taskId: "a", personality: "hype" }, { taskId: "b", personality: "terse" }])).toBe("terse");
    expect(latestRunPersonality([{ taskId: "a", personality: "hype" }, { taskId: "b" }])).toBe("strandly");
  });
});

describe("initialPersonality", () => {
  it("prefers the new chat's choice, then the saved one, then the latest run", () => {
    const runs = [{ taskId: "a", personality: "hype" }];
    expect(initialPersonality({ nav: "chill", stored: "terse", runs })).toBe("chill");
    expect(initialPersonality({ stored: "terse", runs })).toBe("terse");
    expect(initialPersonality({ runs })).toBe("hype");
    expect(initialPersonality({})).toBe("strandly");
  });

  it("skips values that are not presets", () => {
    expect(initialPersonality({ nav: "pirate", stored: "nope", runs: [{ taskId: "a", personality: "chill" }] })).toBe("chill");
  });
});

describe("saved personality", () => {
  it("is per session", () => {
    storePersonality("s1", "chill");
    expect(storedPersonality("s1")).toBe("chill");
    expect(storedPersonality("s2")).toBeNull();
  });

  it("ignores a hand-edited value", () => {
    localStorage.setItem("portal.personality.s1", "pirate");
    expect(storedPersonality("s1")).toBeNull();
  });
});
