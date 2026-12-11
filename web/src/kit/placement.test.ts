import { describe, expect, it } from "vitest";
import { parseLaunchOptions } from "./launch";
import { keptLogin, loginRow, verdict } from "./placement";

const options = parseLaunchOptions({
  default_provider: "claude",
  providers: [
    { provider: "claude", models: [], team: {}, logins: [{ provider: "claude", source: "own" }, { provider: "claude", source: "coordinator" }], default_login: { provider: "claude", source: "own" } },
    {
      provider: "omp",
      models: [],
      team: {},
      logins: [{ provider: "claude", source: "own" }, { provider: "claude", source: "coordinator" }, { provider: "native", source: "own" }],
      default_login: { provider: "claude", source: "own" },
    },
  ],
  placement: {
    mac: {
      claude: { reason: "Claude stays off the Mac" },
      omp: { logins: [{ provider: "claude", source: "own", reason: "Coordinator's only" }], default_login: { provider: "claude", source: "coordinator" } },
    },
  },
});

describe("placement", () => {
  it("denies a harness at a place with its reason, and nothing elsewhere", () => {
    expect(verdict(options, "mac", "claude")).toMatchObject({ denied: true, reason: "Claude stays off the Mac" });
    expect(verdict(options, "host", "claude")).toEqual({ denied: false, logins: [] });
    expect(verdict(options, "mac", "omp").denied).toBe(false);
  });
  it("grays a denied login with its reason and preselects the place's default", () => {
    const row = loginRow(options, "mac", "omp");
    expect(row.logins.map((l) => [l.label, l.reason])).toEqual([
      ["Claude · This worker", "Coordinator's only"],
      ["Claude · Coordinator", undefined],
      ["omp's own login", undefined],
    ]);
    expect(row.default).toEqual({ provider: "claude", source: "coordinator" });
    expect(loginRow(options, "host", "omp").default).toEqual({ provider: "claude", source: "own" });
  });
  it("grays every login of a denied harness", () => {
    expect(loginRow(options, "mac", "claude").logins.every((l) => l.reason === "Claude stays off the Mac")).toBe(true);
    expect(loginRow(options, "mac", "claude").default).toBeUndefined();
  });
  it("keeps a pick the place allows, and moves a denied one to the default", () => {
    const own = { provider: "native" as const, source: "own" as const };
    expect(keptLogin(loginRow(options, "mac", "omp"), own)).toEqual(own);
    expect(keptLogin(loginRow(options, "mac", "omp"), { provider: "claude", source: "own" })).toEqual({ provider: "claude", source: "coordinator" });
  });
});
