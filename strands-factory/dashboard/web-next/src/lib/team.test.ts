import { afterEach, describe, expect, it } from "vitest";
import { agentQueryLogin, configurePortalIdentity, DEFAULT_TEAM_SCOPE } from "./team";
import { filterClause } from "../features/pulls/data";

afterEach(() => configurePortalIdentity({}));
describe("deployment-selected portal identity", () => {
  it("has no real operator or organization defaults", () => {
    configurePortalIdentity({});
    expect(DEFAULT_TEAM_SCOPE).toEqual({ orgs: [], maintainersOrg: "", maintainersTeamSlug: "" });
    expect(agentQueryLogin()).toBe("__unconfigured__");
  });
  it("retargets agent queries and default teams without rebuilding", () => {
    configurePortalIdentity({ agentLogin: "example-first", githubOrgs: ["example-org"], maintainersOrg: "example-org", maintainersTeamSlug: "maintainers" });
    expect(filterClause("strandly", "viewer")).toBe("author:example-first");
    configurePortalIdentity({ agentLogin: "example-second", githubOrgs: ["other-org"] });
    expect(filterClause("strandly", "viewer")).toBe("author:example-second");
    expect(DEFAULT_TEAM_SCOPE.orgs).toEqual(["other-org"]);
  });
});
