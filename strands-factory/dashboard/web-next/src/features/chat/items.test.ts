import { describe, expect, it } from "vitest";
import { excerpt, itemKey, linkedItems, summarizeItem } from "./items";

describe("linkedItems", () => {
  it("finds pull requests and issues in Markdown links and bare URLs", () => {
    const text =
      "Opened [#7301](https://github.com/strands-agents/harness-sdk/pull/7301). See https://github.com/o/r/issues/12 too.";
    expect(linkedItems(text)).toEqual([
      { repo: "strands-agents/harness-sdk", kind: "pr", number: 7301, url: "https://github.com/strands-agents/harness-sdk/pull/7301" },
      { repo: "o/r", kind: "issue", number: 12, url: "https://github.com/o/r/issues/12" },
    ]);
  });

  it("lists an item once, whatever page of it the link points at", () => {
    const text = "https://github.com/o/r/pull/5/files and https://github.com/O/R/pull/5#issuecomment-1";
    expect(linkedItems(text).map(itemKey)).toEqual(["o/r#5"]);
  });

  it("ignores other GitHub links and caps the count", () => {
    expect(linkedItems("https://github.com/o/r/commit/abc and https://github.com/o/r/discussions/3")).toEqual([]);
    const many = [1, 2, 3, 4, 5].map((n) => `https://github.com/o/r/pull/${n}`).join(" ");
    expect(linkedItems(many)).toHaveLength(3);
    expect(linkedItems(undefined)).toEqual([]);
  });
});

describe("summarizeItem", () => {
  it("reads a merged pull request", () => {
    const s = summarizeItem({
      title: "Add jitter",
      state: "closed",
      pull_request: { merged_at: "2026-12-20T10:00:00Z" },
      user: { login: "sam" },
      labels: [{ name: "bug" }, "junk"],
      body: "Fixes it.",
      comments: 2,
    });
    expect(s).toEqual({
      title: "Add jitter",
      state: "merged",
      isPr: true,
      author: "sam",
      updatedAt: undefined,
      body: "Fixes it.",
      labels: ["bug"],
      comments: 2,
    });
  });

  it("tells draft, open and closed apart", () => {
    expect(summarizeItem({ title: "x", state: "open", draft: true, pull_request: {} })?.state).toBe("draft");
    expect(summarizeItem({ title: "x", state: "open" })?.state).toBe("open");
    expect(summarizeItem({ title: "x", state: "closed", pull_request: { merged_at: null } })?.state).toBe("closed");
    expect(summarizeItem({ title: "x", state: "open" })?.isPr).toBe(false);
  });

  it("rejects what is not an issue", () => {
    expect(summarizeItem(null)).toBeNull();
    expect(summarizeItem({ message: "Not Found" })).toBeNull();
  });
});

describe("excerpt", () => {
  it("keeps a short body and drops HTML comments", () => {
    expect(excerpt("<!-- template -->\nHello")).toBe("Hello");
  });

  it("cuts a long body on a line break", () => {
    const body = `${"a".repeat(60)}\n\n${"b".repeat(60)}`;
    expect(excerpt(body, 100)).toBe(`${"a".repeat(60)}…`);
  });
});
