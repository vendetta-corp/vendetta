import { describe, expect, it } from "vitest";
import { parseLaunchOptions } from "./launch";
import { keptLogin, loginRow, modelsOn, verdict } from "./placement";

const own = (provider: string, label: string) => ({ provider, source: "own", label });
const coordinator = (provider: string, label: string) => ({ provider, source: "coordinator", label });
const options = parseLaunchOptions({
  default_provider: "claude",
  ephemeral_after_ms: 1000,
  providers: [
    { provider: "claude", models: [], team: {}, logins: [own("claude", "Claude · This worker"), coordinator("claude", "Claude · Coordinator")], default_login: { provider: "claude", source: "own" } },
    {
      provider: "omp",
      models: [{ id: "anthropic/opus", name: "anthropic/opus", login: "claude" }, { id: "openai-codex/gpt", name: "openai-codex/gpt", login: "codex" }, { id: "any", name: "any" }],
      team: {},
      logins: [own("claude", "Claude · This worker"), coordinator("claude", "Claude · Coordinator"), own("native", "omp's own login")],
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

// The kit decides these (crates/kit/src/logins.rs, fixtures/kit/logins.json); here, that the web reads its answers.
describe("placement through the kit", () => {
  it("denies a harness at a place with its reason, and nothing elsewhere", () => {
    expect(verdict(options, "mac", "claude")).toMatchObject({ denied: true, reason: "Claude stays off the Mac" });
    expect(verdict(options, "host", "claude").denied).toBe(false);
    expect(verdict(options, "mac", "omp").denied).toBe(false);
  });
  it("grays a denied login with its reason and preselects the place's default", () => {
    const row = loginRow(options, "mac", "omp");
    expect(row.map((l) => [l.label, l.allowed, l.reason, l.selected])).toEqual([
      ["Claude · This worker", false, "Coordinator's only", false],
      ["Claude · Coordinator", true, undefined, true],
      ["omp's own login", true, undefined, false],
    ]);
    expect(loginRow(options, "host", "omp").find((l) => l.selected)?.label).toBe("Claude · This worker");
  });
  it("keeps a pick the place allows, and moves a denied one to the preselected", () => {
    const native = { provider: "native" as const, source: "own" as const };
    expect(keptLogin(loginRow(options, "mac", "omp"), native)).toEqual(native);
    expect(keptLogin(loginRow(options, "mac", "omp"), { provider: "claude", source: "own" })).toEqual({ provider: "claude", source: "coordinator" });
  });
  it("offers the picked login's models", () => {
    const omp = options.providers[1];
    expect(modelsOn(options, omp, { provider: "claude", source: "own" }).models.map((m) => m.id)).toEqual(["anthropic/opus", "any"]);
    expect(modelsOn(options, omp, { provider: "native", source: "own" }).models.map((m) => m.id)).toEqual(["any"]);
  });
});
