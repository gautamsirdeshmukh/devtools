import { describe, expect, it } from "vitest";
import type { ActivityRow } from "./data";
import { parseSection, railRows, RAIL_DONE_MAX, RAIL_WORKING_MAX, withParam } from "./sections";

const rows = (n: number): ActivityRow[] =>
  Array.from({ length: n }, (_, i) => ({ key: `k${i}`, title: `t${i}`, fact: "", at: "", sessionId: `s${i}` }));

describe("parseSection", () => {
  it("keeps a known section and falls back to Needs you", () => {
    expect(parseSection("working")).toBe("working");
    expect(parseSection("done")).toBe("done");
    expect(parseSection("everything")).toBe("needs");
    expect(parseSection(null)).toBe("needs");
  });
});

describe("railRows", () => {
  it("caps the rail at 3 working and 6 done, newest first as given", () => {
    const rail = railRows({ working: rows(5), done: rows(9) });
    expect(rail.working.map((r) => r.key)).toEqual(["k0", "k1", "k2"]);
    expect(rail.working).toHaveLength(RAIL_WORKING_MAX);
    expect(rail.done).toHaveLength(RAIL_DONE_MAX);
  });
});

describe("withParam", () => {
  it("sets one key, keeps the others, and drops the key at its default", () => {
    const base = new URLSearchParams("filter=mentioned");
    expect(withParam(base, "section", "done", "needs").toString()).toBe("filter=mentioned&section=done");
    expect(withParam(new URLSearchParams("filter=mentioned&section=done"), "section", "needs", "needs").toString()).toBe("filter=mentioned");
  });
});
