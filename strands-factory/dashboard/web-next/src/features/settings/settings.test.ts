import { describe, expect, it } from "vitest";
import type { GithubViewer } from "../../github/types";
import { sectionFromPath, settingsPath } from "./sections";
import { addOrgs, tokenErrorText, tokenState, type TokenState } from "./settings";

type Gh = Parameters<typeof tokenState>[0];
const base: Gh = { isMock: false, hasToken: true, viewer: null, validating: false, tokenError: null };
const octo: GithubViewer = { login: "octocat", name: "Octo" };

describe("settings", () => {
  it("derives the token state from the GitHub context", () => {
    const cases: [Partial<Gh>, TokenState][] = [
      [{ isMock: true, viewer: octo }, "demo"],
      [{ hasToken: false }, "none"],
      [{ validating: true }, "checking"],
      [{}, "checking"],
      [{ tokenError: 'GitHub GraphQL 401: {"message":"Bad credentials"}' }, "expired"],
      [{ tokenError: "TypeError: Failed to fetch" }, "rejected"],
      [{ viewer: octo }, "connected"],
    ];
    for (const [patch, want] of cases) expect(tokenState({ ...base, ...patch })).toBe(want);
  });

  it("adds typed organizations once each, keeping the list when nothing is new", () => {
    const current = ["Example-Org"];
    const cases: [readonly string[], string, readonly string[]][] = [
      [[], " a-org, b-org  c-org\n", ["a-org", "b-org", "c-org"]],
      [current, "example-org, other", ["Example-Org", "other"]],
      [[], "x, X", ["x"]],
    ];
    for (const [list, raw, want] of cases) expect(addOrgs(list, raw)).toEqual(want);
    expect(addOrgs(current, "  ,EXAMPLE-org ")).toBe(current);
  });

  it("explains a saved token GitHub refused in words", () => {
    expect(tokenErrorText("GitHub GraphQL 403: API rate limit exceeded")).toMatch(/limiting requests/);
    expect(tokenErrorText("GitHub GraphQL 403: forbidden")).toMatch(/approval/);
    expect(tokenErrorText("TypeError: Failed to fetch")).toMatch(/Couldn't reach GitHub/);
    expect(tokenErrorText("GitHub GraphQL: Something odd.")).toBe("GitHub said: GitHub GraphQL: Something odd.");
  });

  it("routes /settings/<section> to its panel, moved sections to their new home, and anything else back to /settings", () => {
    expect(sectionFromPath(undefined)).toBe("index");
    expect(sectionFromPath("appearance")).toBe("appearance");
    expect(sectionFromPath("personalization")).toBe("personalization");
    expect(sectionFromPath("GitHub/")).toBe("account");
    expect(sectionFromPath("advanced")).toBe("account");
    expect(sectionFromPath("context")).toBe("personalization");
    expect(sectionFromPath("themes")).toBeNull();
    expect(sectionFromPath("constructor")).toBeNull();
    expect(sectionFromPath("github/extra")).toBeNull();
    expect(settingsPath("personalization")).toBe("/settings/personalization");
    expect(settingsPath("github")).toBe("/settings/account");
    expect(settingsPath("advanced")).toBe("/settings/account");
    expect(settingsPath("context")).toBe("/settings/personalization");
  });
});
