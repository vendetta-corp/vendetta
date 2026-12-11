import { describe, expect, it, test } from "vitest";
import { choiceOffered, loginLabel, loginsLine, modelsOn, choiceSummary, defaultProject, parseChoiceChange, idleWords, choiceArgs, defaultLabel, keepChoice, launchKey, launchNote, launchPlace, launchProjects, launchWhere, CHATS_PROJECT, resumeNote, modelProblem, parseHarnesses, parseLaunchOptions, parseTeamChoices, projectTeam, providerChoices, rankProjects, sameChoice, sandboxProvider, shortPath, modelName, suggests, teamArg, teamChoice, teamChoiceArgs, withHarnesses } from "./launch";

const harness = (id: string, efforts: string[], capabilities: string[] = []) => ({ id, name: id, capabilities: ["launch", ...capabilities], efforts, launchable: true, running: true });
const harnesses = [
  harness("claude", ["low", "medium", "high", "xhigh", "max"], ["changes_model_live"]),
  harness("codex", ["minimal", "low", "medium", "high", "xhigh"]),
  harness("opencode", []),
];
const options = parseLaunchOptions(
  {
    default_provider: "claude",
    providers: [
      {
        provider: "claude",
        models: [
          { id: "claude-opus-5-5", name: "Opus 5.5" },
          { id: "claude-fable-5-2[1m]", name: "Fable 5.2 (1M context)" },
          { id: "sonnet" },
          "haiku",
          { name: "nameless" },
        ],
        team: { model: "sonnet", effort: null },
      },
      { provider: "codex", models: [], team: {} },
      { provider: "opencode", models: [], team: {} },
      { models: ["broken"] },
    ],
  },
  harnesses,
);

describe("launch options", () => {
  it("reads each provider's choices, dropping malformed ones and empty team parts", () => {
    expect(options.default_provider).toBe("claude");
    expect(options.providers.map((p) => p.provider)).toEqual(["claude", "codex", "opencode"]);
    expect(options.providers[0].team).toEqual({ model: "sonnet" });
    // Each model by id and name; a model the server names by id alone shows its id.
    expect(options.providers[0].models).toEqual([
      { id: "claude-opus-5-5", name: "Opus 5.5" },
      { id: "claude-fable-5-2[1m]", name: "Fable 5.2 (1M context)" },
      { id: "sonnet", name: "sonnet" },
    ]);
    expect(modelName(options.providers[0], "claude-opus-5-5")).toBe("Opus 5.5");
    expect(modelName(options.providers[0], "typed-one")).toBe("typed-one");
    expect(suggests(options.providers[0], "claude-fable-5-2[1m]")).toBe(true);
    expect(suggests(options.providers[0], "opus")).toBe(false);
    expect(parseLaunchOptions(undefined)).toEqual({ default_provider: "", ephemeral_after_ms: 30 * 60 * 1000, providers: [] });
  });

  it("takes each provider's efforts and live changes from its harness, none for one no harness has", () => {
    expect(options.providers.map((p) => p.efforts.length)).toEqual([5, 5, 0]);
    expect(options.providers.map((p) => p.live)).toEqual([true, undefined, undefined]);
    const unknown = parseLaunchOptions({ providers: [{ provider: "zeta", models: [], team: {} }] }, harnesses);
    expect(unknown.providers[0]).toMatchObject({ provider: "zeta", efforts: [] });
    expect(unknown.providers[0].live).toBeUndefined();
    const changed = withHarnesses(options, [harness("claude", ["low"])]);
    expect(changed.providers.map((p) => [p.efforts, p.live])).toEqual([[["low"], undefined], [[], undefined], [[], undefined]]);
  });

  it("reads harnesses, dropping malformed ones", () => {
    const read = parseHarnesses([
      { id: "zeta", name: "Zeta", capabilities: ["launch", 3], efforts: ["low"], launchable: true, running: true, logo: { svg: "logo-svg-a-zeta", png: "logo-png-a-zeta" } },
      { name: "no id" },
      { id: "plain", name: "Plain" },
    ]);
    expect(read).toEqual([
      { id: "zeta", name: "Zeta", logo: { svg: "logo-svg-a-zeta", png: "logo-png-a-zeta" }, capabilities: ["launch"], efforts: ["low"], launchable: true, running: true },
      { id: "plain", name: "Plain", capabilities: [], efforts: [], launchable: false, running: false },
    ]);
    expect(parseHarnesses(undefined)).toEqual([]);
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

  it("labels a default with the config's fallback when it has one", () => {
    expect(defaultLabel("high")).toBe("Default (high)");
    expect(defaultLabel(options.providers[0].team.model)).toBe("Default (sonnet)");
    expect(defaultLabel(undefined)).toBe("Default");
    expect(defaultLabel("")).toBe("Default");
  });
});

describe("a new agent's logins", () => {
  const omp = parseLaunchOptions({
    default_provider: "omp",
    providers: [
      {
        provider: "omp",
        models: [
          { id: "anthropic/opus", login: "claude" },
          { id: "openai-codex/gpt", login: "codex", source: "coordinator" },
          { id: "zai/glm", login: "native" },
          { id: "untagged" },
        ],
        team: {},
        logins: [
          { provider: "claude", source: "own", label: "Claude · This worker" },
          { provider: "codex", source: "coordinator" },
          { provider: "native", source: "own" },
          { provider: "openai", source: "own" },
          { provider: "google", source: "theirs" },
        ],
        default_login: { provider: "codex", source: "coordinator" },
      },
      { provider: "opencode", models: [], team: {} },
    ],
  }).providers;
  it("reads each harness's logins, labelling those the wire leaves unnamed, and drops malformed ones", () => {
    expect(omp[0].logins).toEqual([
      { provider: "claude", source: "own", label: "Claude · This worker" },
      { provider: "codex", source: "coordinator", label: "ChatGPT · Coordinator" },
      { provider: "native", source: "own", label: "omp's own login" },
    ]);
    expect(omp[0].default_login).toEqual({ provider: "codex", source: "coordinator" });
    expect(omp[1].logins).toBeUndefined();
    expect(loginLabel({ provider: "google", source: "own" }, "agy")).toBe("Google · This worker");
  });
  it("offers the models of the picked login, and those tagged with none", () => {
    const ids = (login: Parameters<typeof modelsOn>[1]) => modelsOn(omp[0], login).models.map((m) => m.id);
    expect(ids({ provider: "claude", source: "own" })).toEqual(["anthropic/opus", "untagged"]);
    expect(ids({ provider: "codex", source: "own" })).toEqual(["untagged"]);
    expect(ids({ provider: "codex", source: "coordinator" })).toEqual(["openai-codex/gpt", "untagged"]);
    expect(ids(undefined)).toHaveLength(4);
  });
  it("says where a running agent takes them", () => {
    expect(loginsLine([{ provider: "claude", source: "coordinator" }, { provider: "codex", source: "own" }])).toBe("Claude: Coordinator · ChatGPT: This worker");
    expect(loginsLine([])).toBeUndefined();
  });
});

describe("a manager's team model and effort", () => {
  it("shows a project's workflows' team settings where they differ, else every project's", () => {
    const parsed = parseLaunchOptions({
      default_provider: "claude",
      providers: [{ provider: "claude", models: [], team: { model: "sonnet" } }],
      project_teams: { shop: { claude: { effort: "high" } }, bad: "x" },
    });
    const claude = parsed.providers[0];
    expect(projectTeam(parsed, claude, "shop")).toEqual({ effort: "high" });
    expect(projectTeam(parsed, claude, "web")).toEqual({ model: "sonnet" });
    expect(projectTeam(parsed, claude, undefined)).toEqual({ model: "sonnet" });
    expect(parsed.project_teams).toEqual({ shop: { claude: { effort: "high" } } });
  });

  it("sends a new manager's team choice for its provider with only the parts set, or none", () => {
    expect(teamArg("claude", { model: " opus ", effort: "" })).toEqual({ claude: { model: "opus" } });
    expect(teamArg("codex", { model: "", effort: "high" })).toEqual({ codex: { effort: "high" } });
    expect(teamArg("claude", { model: "gpt-5.5", effort: "low" })).toEqual({ claude: { model: "gpt-5.5", effort: "low" } });
    expect(teamArg("claude", { model: "  ", effort: "" })).toBeUndefined();
    // Without options, the provider is unknown: the team is left to the config.
    expect(teamArg(undefined, { model: "opus", effort: "" })).toBeUndefined();
  });

  it("reads each provider's choice, dropping empty parts and providers with none", () => {
    expect(parseTeamChoices({ choices: { claude: { model: "opus", effort: null }, codex: { effort: "high" }, omp: {}, opencode: { model: "" } } })).toEqual({ claude: { model: "opus" }, codex: { effort: "high" } });
    expect(parseTeamChoices({ choices: {} })).toEqual({});
    expect(parseTeamChoices({})).toBeUndefined();
    expect(parseTeamChoices({ choices: [] })).toBeUndefined();
    expect(parseTeamChoices(null)).toBeUndefined();
  });

  it("prefills a provider's pickers from its choice, empty where it is the config's", () => {
    const choices = { claude: { model: "opus" }, codex: { effort: "xhigh" } };
    expect(teamChoice(choices, "claude")).toEqual({ model: "opus", effort: "" });
    expect(teamChoice(choices, "codex")).toEqual({ model: "", effort: "xhigh" });
    expect(teamChoice(choices, "omp")).toEqual({ model: "", effort: "" });
    expect(teamChoice(undefined, "omp")).toEqual({ model: "", effort: "" });
  });

  it("sets one provider's whole pair, leaving out what goes back to the config", () => {
    expect(teamChoiceArgs("t2", "claude", { model: "opus", effort: "high" })).toEqual({ topic: "t2", provider: "claude", model: "opus", effort: "high" });
    expect(teamChoiceArgs("t2", "codex", { model: "", effort: "" })).toEqual({ topic: "t2", provider: "codex" });
    expect(sameChoice({ model: " opus", effort: "" }, { model: "opus", effort: "" })).toBe(true);
    expect(sameChoice({ model: "opus", effort: "" }, { model: "opus", effort: "low" })).toBe(false);
  });
});

describe("finding a project", () => {
  const projects = [
    { name: "vendetta", cwd: "/home/me/projects/vendetta" },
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
    expect(names("co")).toEqual(["coffee-roaster", "Cobalt", "peak-coach"]);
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

describe("launchProjects", () => {
  const sandbox = (name: string, state = "running", repo = `/home/nora/projects/${name}`) => ({ name, state, repo, origin: "new", image_current: true, memory: "4g", agents: 0 }) as Parameters<typeof launchProjects>[1][number];
  it("offers Chats first and once, starting there with no project and no folder", () => {
    // The server lists Chats too, at the folder its newest agent ran in.
    const listed = [{ name: "pinebox", cwd: "/home/nora/projects/pinebox" }, { name: "Chats", cwd: "/home/nora/.local/share/vendetta/master" }];
    const offered = launchProjects(listed, [sandbox("Chats"), sandbox("pinebox")]);
    expect(offered.map((p) => p.name)).toEqual(["Chats", "pinebox"]);
    expect(offered[0]).toEqual(CHATS_PROJECT);
    expect(launchWhere(offered[0])).toEqual({});
    expect(launchWhere(offered[1])).toEqual({ project: "pinebox", cwd: "/home/nora/projects/pinebox" });
    expect(launchWhere({ name: "qa-hello", cwd: "", group: "g7", by: "Test" })).toEqual({ project: "qa-hello", cwd: "", group: "g7" });
  });
  it("adds the person's sandbox projects the server does not list yet, after its own", () => {
    const listed = [{ name: "shop", cwd: "/home/nora/projects/shop" }];
    expect(launchProjects(listed, [sandbox("shop"), sandbox("groceries"), sandbox("garden", "stopped")]).map((p) => p.name)).toEqual(["Chats", "shop", "groceries", "garden"]);
    expect(launchProjects([], [sandbox("groceries")])).toEqual([CHATS_PROJECT, { name: "groceries", cwd: "/home/nora/projects/groceries" }]);
  });
  it("offers a project another person shares, named by its group, while their Vendetta is linked", () => {
    const received = [
      { id: "s1", project: "qa-hello", group: "g7", by: "Test", person: "test", state: "linked" as const },
      { id: "s2", project: "trip", group: "g8", by: "Boris", person: "boris", state: "unreachable" as const },
      { id: "s3", project: "nogroup", by: "Ana", person: "ana", state: "linked" as const },
    ];
    const offered = launchProjects([{ name: "qa-hello", cwd: "/home/qa1/projects/qa-hello" }], [], received);
    expect(offered).toEqual([
      CHATS_PROJECT,
      { name: "qa-hello", cwd: "/home/qa1/projects/qa-hello" },
      { name: "qa-hello", cwd: "", group: "g7", by: "Test" },
    ]);
    expect(offered.map(launchKey)).toEqual(["Chats", "qa-hello", "g7"]);
  });
  it("leaves out one still being made", () => {
    expect(launchProjects([], [sandbox("soup", "absent")])).toEqual([CHATS_PROJECT]);
    // Unless its create job is done: the list is a moment behind.
    const done = { id: "j", kind: "project_create", target: "soup", steps: [], state: "done", started_ms: 1 } as unknown as NonNullable<Parameters<typeof launchProjects>[3]>[number];
    expect(launchProjects([], [sandbox("soup", "absent")], [], [done]).map((p) => p.name)).toEqual(["Chats", "soup"]);
    // Beside a project another person shares: both are offered, each by its own key.
    const share = { id: "r1", project: "recipes", group: "g-ana-recipes", by: "Ana", state: "linked" } as NonNullable<Parameters<typeof launchProjects>[2]>[number];
    expect(launchProjects([], [sandbox("soup", "absent")], [share], [done]).map(launchKey)).toEqual(["Chats", "soup", "g-ana-recipes"]);
  });
});

describe("where an agent starts, as said", () => {
  it("names the sandbox or the project, and the Agents window only for the admin's own projects", () => {
    expect(launchPlace(true, true)).toBe("sandbox");
    expect(launchPlace(false, false)).toBe("app");
    expect(launchPlace(true, false)).toBe("terminal");
    expect(launchNote("sandbox", false)).toBe("It starts in the project’s sandbox.");
    expect(launchNote("app", false)).toBe("It starts in the project.");
    for (const place of ["sandbox", "app"] as const) {
      expect(launchNote(place, true)).not.toMatch(/Agents window|terminal|pane/);
      expect(resumeNote(place, "soup")).toBe("Resumes the conversation in soup.");
    }
    expect(launchNote("terminal", false)).toContain("Agents window");
  });
});

describe("the new chat screen", () => {
  const p = (name: string, cwd = `/home/me/projects/${name}`, by?: string) => ({ name, cwd, ...(by ? { by } : {}) });
  it("starts where it was opened, else in Chats", () => {
    const list = [CHATS_PROJECT, p("shared", "/x", "Ana"), p("vendetta"), p("conversations")];
    expect(defaultProject(list)).toBe(CHATS_PROJECT);
    expect(defaultProject(list, "vendetta")?.name).toBe("vendetta");
    expect(defaultProject(list, "Chats")).toBe(CHATS_PROJECT);
    expect(defaultProject([p("shared", "/x", "Ana"), p("dot")])?.name).toBe("dot");
    expect(defaultProject([])).toBeUndefined();
    // Opened from a project it cannot start in, it picks none rather than another.
    expect(defaultProject(list, "shkolo-calendar")).toBeUndefined();
  });
  it("says how long an ephemeral chat may stay idle", () => {
    expect(idleWords(30 * 60_000)).toBe("30 min");
    expect(idleWords(2 * 3_600_000)).toBe("2 h");
    expect(idleWords(90 * 60_000)).toBe("1.5 h");
    expect(idleWords(2 * 86_400_000)).toBe("2 d");
  });
});

describe("a running agent's model and effort", () => {
  const claude = { provider: "claude", models: [{ id: "opus", name: "Opus (latest)" }], efforts: ["low"], live: true as const, team: {} };
  const codex = { provider: "codex", models: [], efforts: ["low"], team: {} };

  test("are offered where the agent runs here and its provider changes them live", () => {
    expect(choiceOffered({ state: "running" }, claude)).toBe(true);
    expect(choiceOffered({ state: "idle" }, claude)).toBe(true);
    expect(choiceOffered({ state: "exited" }, claude)).toBe(false);
    expect(choiceOffered({ state: "idle" }, codex)).toBe(false);
    expect(choiceOffered({ state: "idle", shared: { by: "Ana", person: "ana" } as never }, claude)).toBe(false);
    expect(choiceOffered({ state: "idle", sandbox: { name: "box" } as never }, claude)).toBe(false);
    expect(choiceOffered(undefined, claude)).toBe(false);
  });

  test("say what the agent runs on now, or once its turn ends", () => {
    expect(parseChoiceChange({ queued: true })).toBeUndefined();
    const now = parseChoiceChange({ model: "sonnet", effort: "low", queued: false, saved: true });
    expect(now).toEqual({ model: "sonnet", effort: "low", queued: false, saved: true });
    expect(choiceSummary(now!)).toBe("Now on sonnet, low effort");
    expect(choiceSummary({ model: "claude-opus-5-5", queued: false, saved: true }, { provider: "claude", models: [{ id: "claude-opus-5-5", name: "Opus 5.5" }], efforts: [], team: {} })).toBe("Now on Opus 5.5");
    expect(choiceSummary({ effort: "max", queued: true, saved: false })).toBe("Switches to max effort when this turn ends");
  });
});

describe("a sandbox launch's harness", () => {
  const harness = (id: string, sandboxes: boolean) => ({ id, name: id, capabilities: sandboxes ? ["launch", "sandboxes"] : ["launch"], efforts: [], launchable: true, running: true });
  const listed = [harness("codex", false), harness("omp", true), harness("claude", true)];

  it("takes the chosen one, else the default, else Claude whatever the order, else the first sandboxes run", () => {
    expect(sandboxProvider(listed, "omp", "claude")).toBe("omp");
    expect(sandboxProvider(listed, "codex", "omp")).toBe("omp");
    expect(sandboxProvider(listed, "codex", "codex")).toBe("claude");
    expect(sandboxProvider(listed, "", undefined)).toBe("claude");
    expect(sandboxProvider([harness("omp", true)], "codex", "codex")).toBe("omp");
    expect(sandboxProvider([harness("codex", false)], "codex", "codex")).toBeUndefined();
  });
});
