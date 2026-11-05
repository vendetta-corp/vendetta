import { describe, expect, it } from "vitest";
import { choiceArgs, keepChoice, modelProblem, parseLaunchOptions, providerChoices, rankProjects, shortPath, teamDefaults } from "./launch";

const options = parseLaunchOptions({
  default_provider: "claude",
  providers: [
    { provider: "claude", models: ["opus", "sonnet", "haiku"], efforts: ["low", "medium", "high", "xhigh", "max"], team: { model: "sonnet", effort: null } },
    { provider: "codex", models: [], efforts: ["minimal", "low", "medium", "high", "xhigh"], team: {} },
    { provider: "opencode", models: [], efforts: [], team: {} },
    { models: ["broken"] },
  ],
});

describe("launch options", () => {
  it("reads each provider's choices, dropping malformed ones and empty team parts", () => {
    expect(options.default_provider).toBe("claude");
    expect(options.providers.map((p) => p.provider)).toEqual(["claude", "codex", "opencode"]);
    expect(options.providers[0].team).toEqual({ model: "sonnet" });
    expect(parseLaunchOptions(undefined)).toEqual({ default_provider: "", providers: [] });
  });

  it("finds the default provider's choices for the empty provider", () => {
    expect(providerChoices(options, "")?.provider).toBe("claude");
    expect(providerChoices(options, "codex")?.efforts[0]).toBe("minimal");
    expect(providerChoices(options, "omp")).toBeUndefined();
    expect(providerChoices(undefined, "")).toBeUndefined();
  });

  it("keeps a model and effort only where the new provider has them", () => {
    const [claude, codex, opencode] = options.providers;
    expect(keepChoice({ model: "opus", effort: "high" }, claude, codex)).toEqual({ model: "", effort: "high" });
    expect(keepChoice({ model: "my-model", effort: "max" }, claude, codex)).toEqual({ model: "", effort: "" });
    expect(keepChoice({ model: "", effort: "low" }, codex, opencode)).toEqual({ model: "", effort: "" });
    // The default provider and naming it are the same provider.
    expect(keepChoice({ model: "my-model", effort: "max" }, claude, providerChoices(options, "claude"))).toEqual({ model: "my-model", effort: "max" });
  });

  it("sends only what was chosen, and checks a typed model as the server does", () => {
    expect(choiceArgs({ model: "", effort: "" })).toEqual({});
    expect(choiceArgs({ model: " gpt-5.5 ", effort: "high" })).toEqual({ model: "gpt-5.5", effort: "high" });
    expect(modelProblem("")).toBeUndefined();
    expect(modelProblem("claude-opus-4-1")).toBeUndefined();
    expect(modelProblem("two words")).toBe("A model name is one word.");
    expect(modelProblem("--yolo")).toBe("A model name cannot start with -.");
    expect(modelProblem("x".repeat(257))).toBe("A model name is at most 256 characters.");
  });

  it("says what a manager's agents run with", () => {
    expect(teamDefaults({ model: "sonnet", effort: "high" })).toBe("sonnet, high effort");
    expect(teamDefaults({ effort: "low" })).toBe("low effort");
    expect(teamDefaults({})).toBeUndefined();
  });
});

describe("finding a project", () => {
  const projects = [
    { name: "muxscope", cwd: "/home/me/projects/muxscope" },
    { name: "peak-coach", cwd: "/home/me/projects/peak-coach" },
    { name: "homelab", cwd: "/home/me/infra/homelab" },
    { name: "coffee-roaster", cwd: "/home/me/projects/coffee-roaster" },
    { name: "Cobalt", cwd: "/srv/cobalt" },
    { name: "router-firmware", cwd: "/home/me/infra/router-firmware" },
  ];
  const names = (query: string) => rankProjects(projects, query).map((p) => p.name);

  it("keeps the server's order without a search", () => {
    expect(names("")).toEqual(projects.map((p) => p.name));
    expect(names("  ")).toEqual(projects.map((p) => p.name));
  });

  it("ranks name prefixes, then names containing it, then folders, each in the server's order, ignoring case", () => {
    expect(names("co")).toEqual(["coffee-roaster", "Cobalt", "muxscope", "peak-coach"]);
    expect(names("CO")).toEqual(names("co"));
    expect(names("infra")).toEqual(["homelab", "router-firmware"]);
    expect(names("~/infra")).toEqual(["homelab", "router-firmware"]);
    expect(names("zzz")).toEqual([]);
  });

  it("shortens the home folder", () => {
    expect(shortPath("/home/me/projects/dot")).toBe("~/projects/dot");
    expect(shortPath("/Users/me")).toBe("~");
    expect(shortPath("/srv/cobalt")).toBe("/srv/cobalt");
    expect(shortPath("/home/me2x")).toBe("~");
  });
});
