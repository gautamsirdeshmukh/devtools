import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it } from "vitest";
import { BUSY_NOTICE } from "./useOverview";
import type { NeedItem } from "./data";
import { NeedCard } from "./NeedCard";

const item: NeedItem = {
  id: "ci:acme/app#7:sha7",
  kind: "ci",
  title: "Add jitter to retry backoff",
  reason: "CI failed",
  where: "app #7 · your PR",
  text: "`test_retry` timed out.",
  take: true,
  at: new Date().toISOString(),
  sessionId: "gh-acme-app-12345678-pr-7",
  primary: { type: "ask", label: "Ask Strandly why", message: "Why?", done: "You asked Strandly" },
  secondary: { type: "open", label: "Open PR", to: "/pulls/acme/app/7" },
};

const render = (notice?: string) =>
  renderToString(
    <MemoryRouter>
      <NeedCard item={item} pending={false} notice={notice} onAct={() => {}} onDismiss={() => {}} />
    </MemoryRouter>,
  );

describe("NeedCard", () => {
  it("names the card by its title and the dismiss button by what it dismisses", () => {
    const html = render();
    expect(html).toMatch(/<article[^>]*aria-labelledby="([^"]+)"[\s\S]*<h3 id="\1"[^>]*>Add jitter to retry backoff<\/h3>/);
    expect(html).toContain('aria-label="Dismiss: Add jitter to retry backoff"');
    expect(html).toContain("<code>test_retry</code>");
    expect(html).not.toContain('role="status"');
  });

  it("shows the busy notice as a status message", () => {
    expect(render(BUSY_NOTICE)).toContain(`role="status">${BUSY_NOTICE.replace(/'/g, "&#x27;")}</p>`);
  });
});
