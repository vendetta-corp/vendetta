// The mock's providers as plugins publish them (docs/dev/plugin-ui-providers.md):
// each a `connections` contribution whose page holds a `provider` node, all made
// up so the client is shown to draw them from data alone. Acme Code (a device
// code, and while connected a `new_project` source), Vault (a secret), Weather
// (a flow kind and an action no client knows), Lab (a status no client knows,
// with its own image icon), and what the admin gives, published by the worker as
// plugin `muxscope`: a provider, and the admin's tools picked for this person,
// listed read-only beneath it (`items`). On the admin's side, `muxscope` also
// draws what each person takes from them in their People card (`people`,
// inline, page `people-NAME`), and the admin's per-person picker of their tools
// (`people`, page `share-NAME`): both mock/sharing.ts's.
//   /providers/authorize?id=acme     the person entered the code (or was connected already): Acme Code connects
//   /providers/reset                 every provider as it started
//   /providers/none[?off]            no plugin offers a connection while on
type J = any;

export interface ProvidersDeps {
  /** The admin's tools picker for a person (`_machines`: the admin's own container projects), and its actions. */
  tools: { page(person: string): J | undefined; act(args: J): J; admin(): boolean };
  /** What a person takes from the admin (`_machines`: nothing), and its switches. */
  given: { page(person: string): J | undefined; act(person: string, args: J): J };
}

const LAB_ICON =
  "data:image/svg+xml;base64," +
  Buffer.from('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="none" stroke="#888" stroke-width="2"/><circle cx="12" cy="12" r="3" fill="#888"/></svg>').toString("base64");

const REPOS: J[] = [
  { id: "r1", title: "acme/rockets", subtitle: "Rocket-powered roller skates", private: true, updated_ms: 0, clone_url: "https://code.acme.test/acme/rockets.git" },
  { id: "r2", title: "acme/anvils", subtitle: "Falling objects, tested", updated_ms: 0, clone_url: "https://code.acme.test/acme/anvils.git" },
  { id: "r3", title: "wile/blueprints", private: true, updated_ms: 0, clone_url: "https://code.acme.test/wile/blueprints.git" },
  { id: "r4", title: "wile/birdseed", subtitle: "Bait", updated_ms: 0, clone_url: "https://code.acme.test/wile/birdseed.git" },
];

/** Each provider: the plugin that publishes it, its page, and the `provider` node's fields; `actions` by id. */
function initial(): J[] {
  return [
    { plugin: "acme", page: "acme", name: "Acme Code", description: "Your Acme Code account, for your projects", icon: { symbol: "code" }, origin: "own", state: { status: "not_connected" }, actions: ["connect"] },
    { plugin: "vault", page: "vault", name: "Vault", description: "Secrets your agents can read", icon: { symbol: "key" }, origin: "own", state: { status: "not_connected" }, actions: ["connect"] },
    {
      plugin: "weather",
      page: "weather",
      name: "Weather",
      description: "Forecasts for scheduled agents",
      icon: { symbol: "umbrella" },
      origin: "own",
      state: { status: "connecting", flow: { kind: "carrier_pigeon", roost: "north" } },
      actions: ["cancel", "teleport"],
    },
    { plugin: "lab", page: "lab", name: "Lab", icon: { image: LAB_ICON }, origin: "own", state: { status: "hibernating", detail: "Asleep until Monday" }, actions: [] },
    { plugin: "muxscope", page: "models", name: "Shared models", description: "Model access the admin gives you", icon: { symbol: "sparkles" }, origin: "admin", state: { status: "shared", detail: "From Georgi" }, actions: [] },
    {
      plugin: "muxscope",
      page: "given-tools",
      name: "Tools from Georgi",
      icon: { symbol: "box" },
      origin: "admin",
      state: { status: "shared", detail: "4 from Georgi" },
      actions: [],
      items: [
        { id: "mcp:almanac", title: "almanac", subtitle: "MCP server", status: "shared", detail: "Runs as Georgi" },
        { id: "skill:brewing", title: "brewing", subtitle: "Skill", status: "shared", detail: "Steeps, ferments, and bottles" },
        { id: "skill:knots", title: "knots", subtitle: "Skill", status: "shared", detail: "Ties and unties them" },
        { id: "skill:telescopes", title: "telescopes", subtitle: "Skill", status: "polishing", detail: "Being copied again" },
        { id: "broken" },
      ],
    },
  ];
}

/** The shared-tools picker's plugin and its `people` contribution's page prefix. */
export const TOOLS_PLUGIN = "toolbox";
const TOOLS_PREFIX = "share";
/** The worker's People switches' page prefix. */
const GIVEN_PREFIX = "people-";

export function createProviders(d: ProvidersDeps) {
  let providers = initial();
  /** `/providers/none`: no plugin offers a connection. */
  let none = false;
  /** Called when what is published changed: open pages get their patches. */
  const hooks = { changed: () => {} };
  const of = (plugin: string, page: string) => providers.find((p) => p.plugin === plugin && p.page === page);
  const set = (p: J, state: J, actions: string[]) => {
    p.state = state;
    p.actions = actions;
    hooks.changed();
  };

  /** Every contribution these plugins publish now. */
  function contributions(): J[] {
    const list: J[] = none ? [] : providers.map((p, order) => ({ plugin: p.plugin, id: p.page, slot: "connections", label: p.name, order, on: { page: p.page } }));
    const acme = of("acme", "acme");
    if (!none && acme?.state.status === "connected") list.push({ plugin: "acme", id: "acme-source", slot: "new_project", label: "Copy from Acme Code", on: { action: "list" } });
    if (d.tools.admin()) list.push({ plugin: "muxscope", id: "given", slot: "people", label: "Takes from you", inline: true, order: 0, on: { page: "people" } });
    if (d.tools.admin()) list.push({ plugin: TOOLS_PLUGIN, id: "shared-tools", slot: "people", label: "Workshop tools", icon: { symbol: "box" }, on: { page: TOOLS_PREFIX } });
    return list;
  }

  /** A page these plugins publish, or nothing. */
  function page(plugin: string, id: string): J | undefined {
    if (plugin === TOOLS_PLUGIN) return id.startsWith(`${TOOLS_PREFIX}-`) ? d.tools.page(id.slice(TOOLS_PREFIX.length + 1)) : undefined;
    if (plugin === "muxscope" && id.startsWith(GIVEN_PREFIX)) return d.given.page(id.slice(GIVEN_PREFIX.length));
    const p = of(plugin, id);
    if (!p || none) return undefined;
    const { plugin: _, page: __, actions, ...fields } = p;
    return {
      title: p.name,
      root: "provider",
      nodes: { provider: { kind: "provider", ...structuredClone(fields), actions: actions.map((a: string) => ({ id: a, on: { action: a } })) } },
    };
  }

  const owns = (plugin: string) => plugin === TOOLS_PLUGIN || providers.some((p) => p.plugin === plugin);

  /** An action of one of these plugins, as the worker passes it: `{ok, notice?, message?, items?, cursor?}`, or a promise of one. */
  function act(plugin: string, pageId: string | undefined, action: string, args: J, context: J): J | Promise<J> {
    if (plugin === TOOLS_PLUGIN) return d.tools.act(args);
    if (plugin === "muxscope" && pageId?.startsWith(GIVEN_PREFIX)) return d.given.act(pageId.slice(GIVEN_PREFIX.length), args);
    const fail = (message: string) => ({ ok: false, message });
    if (plugin === "acme" && action === "list" && !pageId) {
      const query = String(context?.query ?? "").toLowerCase();
      const now = Date.now();
      const items = REPOS.map((r, i) => ({ ...r, updated_ms: now - (i + 1) * 3 * 3_600_000 })).filter((r) => !query || r.title.toLowerCase().includes(query));
      return new Promise((resolve) => setTimeout(() => resolve({ ok: true, items }), 150));
    }
    const p = pageId ? of(plugin, pageId) : undefined;
    if (!p) return fail("No such action");
    if (!p.actions.includes(action)) return fail(`${p.name} can't ${action} now.`);
    switch (action) {
      case "connect":
        if (p.plugin === "acme") set(p, { status: "connecting", flow: { kind: "device_code", code: "WDJB-MJHT", url: "https://code.acme.test/login/device", expires_ms: Date.now() + 15 * 60_000 } }, ["cancel"]);
        else if (p.plugin === "vault") set(p, { status: "connecting", flow: { kind: "secret", label: "Access token", placeholder: "vlt_…", help_url: "https://vault.acme.test/tokens" } }, ["cancel", "submit"]);
        else set(p, { status: "connecting", flow: { kind: "carrier_pigeon" } }, ["cancel"]);
        return { ok: true };
      case "cancel":
        set(p, { status: "not_connected" }, ["connect"]);
        return { ok: true };
      case "disconnect":
        set(p, { status: "not_connected", ...(p.plugin === "acme" ? { detail: "Acme Code keeps its grant until you revoke it there" } : {}) }, ["connect"]);
        return { ok: true };
      case "submit": {
        const secret = String(context?.secret ?? "");
        if (!secret) return fail("Enter the token.");
        if (secret === "wrong") return fail("Vault refused that token.");
        set(p, { status: "connected", account: "ops-bot" }, ["disconnect"]);
        return { ok: true };
      }
    }
    return fail("Unsupported");
  }

  function route(url: URL): Response | undefined {
    if (url.pathname === "/providers/none") {
      none = !url.searchParams.has("off");
      hooks.changed();
      return new Response(none ? "none" : "offered");
    }
    if (url.pathname === "/providers/reset") {
      reset();
      hooks.changed();
      return new Response("reset");
    }
    if (url.pathname === "/providers/authorize") {
      const p = providers.find((p) => p.plugin === url.searchParams.get("id"));
      if (!p) return new Response("no such provider", { status: 404 });
      set(p, { status: "connected", account: "wile-e", detail: "Expires in 8 hours" }, ["disconnect"]);
      return new Response("connected");
    }
    return undefined;
  }

  function reset() {
    providers = initial();
    none = false;
  }
  return { contributions, page, act, owns, route, reset, hooks };
}
