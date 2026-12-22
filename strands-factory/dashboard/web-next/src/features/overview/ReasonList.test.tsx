import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it } from "vitest";
import type { ReasonRow } from "./buckets";
import { ReasonList } from "./ReasonList";

const row: ReasonRow = {
  key: "acme/app#7",
  kind: "pr",
  repo: "acme/app",
  number: 7,
  title: "Add jitter to retry backoff",
  url: "https://github.com/acme/app/pull/7",
  updatedAt: new Date().toISOString(),
  author: "dana",
  isDraft: false,
  ci: "failure",
  reasons: new Set(["mentioned", "assigned"]),
};

const render = (rows: ReasonRow[], total = rows.length) =>
  renderToString(
    <MemoryRouter>
      <ReasonList reason="mentioned" rows={rows} total={total} viewer="sam" moreHref="https://github.com/search?q=x" />
    </MemoryRouter>,
  );

describe("ReasonList", () => {
  it("opens the item's page, names Ask Strandly by the item, and tags only the other reasons", () => {
    const html = render([row]);
    expect(html).toMatch(/<a[^>]*href="\/pulls\/acme\/app\/7"[^>]*>Add jitter to retry backoff<\/a>/);
    expect(html).toContain('aria-label="Ask Strandly about Add jitter to retry backoff"');
    expect(html).toContain('aria-label="Checks failed"');
    expect(html).toContain(">Assigned<");
    expect(html).not.toContain(">Mentioned<");
  });

  it("says when GitHub has more than the first page", () => {
    expect(render([row], 52).replace(/<!-- -->/g, "")).toContain("Showing the newest 1 of 52. See all on GitHub");
    expect(render([row])).not.toContain("See all on GitHub");
  });
});
