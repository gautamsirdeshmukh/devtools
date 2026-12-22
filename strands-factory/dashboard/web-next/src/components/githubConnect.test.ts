import { describe, expect, it } from "vitest";
import type { TokenCheck } from "../github/types";
import { checkToken, classicTokenUrl, fineGrainedTokenUrl, tokenKind } from "./githubConnect";

const FINE = `github_pat_${"A".repeat(22)}_${"b".repeat(59)}`;
const CLASSIC = `ghp_${"c".repeat(36)}`;
const octo: TokenCheck = { viewer: { login: "octocat", name: "Octo", avatarUrl: "https://avatars.example/u/1" }, scopes: ["repo", "read:org"] };

describe("connecting GitHub", () => {
  it("prefills GitHub's fine-grained token page with read access, and write only when asked", () => {
    const read = new URL(fineGrainedTokenUrl({ access: "read", owner: "example-org", origin: "https://portal.example.com" }));
    expect(read.origin + read.pathname).toBe("https://github.com/settings/personal-access-tokens/new");
    expect(Object.fromEntries(read.searchParams)).toMatchObject({
      name: "Strandly portal",
      target_name: "example-org",
      expires_in: "90",
      pull_requests: "read",
      issues: "read",
      contents: "read",
      actions: "read",
      statuses: "read",
      members: "read",
    });
    expect(read.searchParams.get("name")!.length).toBeLessThanOrEqual(40);
    expect(read.searchParams.get("description")).toContain("https://portal.example.com");

    const write = new URL(fineGrainedTokenUrl({ access: "write" }));
    expect(write.searchParams.get("contents")).toBe("write");
    expect(write.searchParams.get("pull_requests")).toBe("write");
    expect(write.searchParams.get("actions")).toBe("write");
    // Organization permissions are valid only for an organization owner.
    expect(write.searchParams.has("target_name")).toBe(false);
    expect(write.searchParams.has("members")).toBe(false);

    expect(new URL(classicTokenUrl("read")).searchParams.get("scopes")).toBe("read:org");
    expect(new URL(classicTokenUrl("write")).searchParams.get("scopes")).toBe("repo,read:org");
  });

  it("tells the kinds of pasted value apart", () => {
    expect([FINE, CLASSIC, "a".repeat(40), `gho_${"d".repeat(36)}`, `ghs_${"e".repeat(36)}`, "hunter2"].map(tokenKind)).toEqual([
      "fine-grained",
      "classic",
      "classic",
      "oauth",
      "app",
      "unknown",
    ]);
  });

  it("checks a pasted token and says in words why one can't be used", async () => {
    const ok = await checkToken(` ${CLASSIC}\n`, "read", async (t) => {
      expect(t).toBe(CLASSIC);
      return octo;
    });
    expect(ok).toEqual({ ok: true, info: { login: "octocat", name: "Octo", avatarUrl: octo.viewer.avatarUrl, kind: "classic", access: "read", scopes: ["repo", "read:org"] } });
    // GitHub reports no scopes for a fine-grained token; the access chosen here stands.
    const fine = await checkToken(FINE, "write", async () => ({ ...octo, scopes: [] }));
    expect(fine.ok && fine.info.scopes).toBeNull();

    const never = async (): Promise<TokenCheck> => {
      throw new Error("must not ask GitHub");
    };
    const problems = await Promise.all([
      checkToken("hunter2", "read", never),
      checkToken(`ghs_${"e".repeat(36)}`, "read", never),
      checkToken(FINE, "read", async () => Promise.reject(new Error('GitHub GraphQL 401: {"message":"Bad credentials"}'))),
      checkToken(FINE, "read", async () => Promise.reject(new Error("GitHub GraphQL 403: API rate limit exceeded"))),
      checkToken(FINE, "read", async () => Promise.reject(new Error("GitHub GraphQL 403: forbidden"))),
      checkToken(FINE, "read", async () => Promise.reject(new TypeError("Failed to fetch"))),
    ]);
    expect(problems.map((r) => (r.ok ? "" : r.problem))).toEqual([
      expect.stringMatching(/doesn't look like a GitHub token/),
      expect.stringMatching(/GitHub App token/),
      expect.stringMatching(/doesn't recognize this token/),
      expect.stringMatching(/limiting requests/),
      expect.stringMatching(/approve/),
      expect.stringMatching(/Couldn't reach GitHub/),
    ]);
  });
});
