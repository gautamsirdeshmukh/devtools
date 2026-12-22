import { describe, expect, it } from "vitest";
import { isExternalHref } from "../App";

describe("isExternalHref", () => {
  it("passes URLs with a scheme through and keeps app paths in the router", () => {
    for (const href of ["https://github.com/settings/tokens/new", "http://x.test", "mailto:a@b.c"]) expect(isExternalHref(href)).toBe(true);
    for (const href of ["/settings/github", "/chat/abc", "pulls"]) expect(isExternalHref(href)).toBe(false);
  });
});
