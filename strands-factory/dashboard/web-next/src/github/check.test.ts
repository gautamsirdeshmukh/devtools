import { afterEach, describe, expect, it, vi } from "vitest";
import { LiveGitHubClient } from "./client";

describe("LiveGitHubClient.check", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("returns the viewer with its avatar, and a classic token's scopes from X-OAuth-Scopes", async () => {
    const viewer = { login: "octocat", name: null, avatarUrl: "https://avatars.example/u/1" };
    const reply = (scopes: string | null) =>
      new Response(JSON.stringify({ data: { viewer } }), { headers: scopes === null ? {} : { "x-oauth-scopes": scopes } });
    vi.stubGlobal("fetch", vi.fn().mockResolvedValueOnce(reply("repo, read:org")).mockResolvedValueOnce(reply(null)));
    const client = new LiveGitHubClient("t");
    expect(await client.check()).toEqual({ viewer: { login: "octocat", name: "octocat", avatarUrl: viewer.avatarUrl }, scopes: ["repo", "read:org"] });
    expect((await client.check()).scopes).toBeNull();
  });
});
