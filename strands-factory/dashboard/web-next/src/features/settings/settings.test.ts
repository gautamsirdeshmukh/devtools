import { describe, expect, it } from "vitest";
import { addOrgs, initial, tokenErrorText, tokenState } from "./settings";

const base = { isMock: false, hasToken: true, viewer: null, validating: false, tokenError: null };

describe("tokenState", () => {
  it("is the demo identity on mock data without a token", () => {
    expect(tokenState({ ...base, isMock: true, viewer: { login: "demo", name: "Demo" } })).toBe("demo");
  });

  it("is none on live data without a token", () => {
    expect(tokenState({ ...base, hasToken: false })).toBe("none");
  });

  it("is checking while a saved token is validated, or before its viewer arrives", () => {
    expect(tokenState({ ...base, validating: true })).toBe("checking");
    expect(tokenState(base)).toBe("checking");
  });

  it("is rejected when validation failed", () => {
    expect(tokenState({ ...base, tokenError: "Bad credentials" })).toBe("rejected");
  });

  it("is connected once the viewer resolves", () => {
    expect(tokenState({ ...base, viewer: { login: "octocat", name: "Octo" } })).toBe("connected");
  });
});

describe("addOrgs", () => {
  it("splits on commas and whitespace and trims", () => {
    expect(addOrgs([], " a-org, b-org  c-org\n")).toEqual(["a-org", "b-org", "c-org"]);
  });

  it("skips organizations already listed, ignoring case", () => {
    expect(addOrgs(["Example-Org"], "example-org, other")).toEqual(["Example-Org", "other"]);
    expect(addOrgs([], "x, X")).toEqual(["x"]);
  });

  it("returns the same list when nothing is new", () => {
    const current = ["a"];
    expect(addOrgs(current, "  ,A ")).toBe(current);
    expect(addOrgs(current, "")).toBe(current);
  });
});

describe("initial", () => {
  it("takes the first letter or digit, uppercased", () => {
    expect(initial("sam@example.com")).toBe("S");
    expect(initial("  _9lives")).toBe("9");
    expect(initial("élodie")).toBe("É");
  });

  it("falls back to a question mark", () => {
    expect(initial("")).toBe("?");
    expect(initial("@-")).toBe("?");
  });
});

describe("tokenErrorText", () => {
  it("explains a refused or unreachable token in words", () => {
    expect(tokenErrorText('GitHub GraphQL 401: {"message":"Bad credentials"}')).toMatch(/didn't accept/);
    expect(tokenErrorText("GitHub GraphQL 403: forbidden")).toMatch(/refused/);
    expect(tokenErrorText("TypeError: Failed to fetch")).toMatch(/Couldn't reach GitHub/);
  });

  it("keeps any other message, ending it once", () => {
    expect(tokenErrorText("GitHub GraphQL: Something odd.")).toBe(
      "GitHub GraphQL: Something odd. Check the value and its permissions, then save it again.",
    );
    expect(tokenErrorText("  ")).toBe("Check the value and its permissions, then save it again.");
  });
});
