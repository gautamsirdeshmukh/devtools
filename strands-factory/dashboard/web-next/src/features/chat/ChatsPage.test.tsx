import { renderToString } from "react-dom/server";
import { MemoryRouter } from "react-router-dom";
import { describe, expect, it } from "vitest";
import { SearchResults } from "./ChatsPage";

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
