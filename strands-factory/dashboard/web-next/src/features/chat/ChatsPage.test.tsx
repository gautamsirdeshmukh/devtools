import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it } from "vitest";
import { previewOf, SearchResults } from "./ChatsPage";

describe("SearchResults", () => {
  it("is a labelled live region with a heading", () => {
    const html = renderToString(
      <MemoryRouter>
        <SearchResults found={{ data: [], loading: false, error: null }} />
      </MemoryRouter>,
    );
    expect(html).toMatch(/role="region" aria-label="Past session search results" aria-live="polite"/);
    expect(html).toMatch(/<h3[^>]*>Search results<\/h3>/);
  });
});

describe("previewOf", () => {
  const base = { session_id: "portal-sam-20261221-0123abcd", runs: 1, tokens_total: 0 };
  it("prefers what Strandly said last", () => {
    expect(previewOf({ ...base, result_summary: "Opened #7301.\nMore", latest_prompt: "Port it" })).toBe("Opened #7301.");
  });
  it("says why the last run failed", () => {
    expect(previewOf({ ...base, last_status: "failed", error: "sandbox out of disk", result_summary: "x" })).toBe("sandbox out of disk");
  });
  it("falls back to the ask", () => {
    expect(previewOf({ ...base, title: "Port", latest_prompt: "Port the eval runner" })).toBe("Port the eval runner");
  });
});
