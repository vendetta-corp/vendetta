// The mock's providers (docs/app-protocol.md "Providers"), all made up so the
// client is shown to render them from data alone: Acme Code (a device code, a
// project source, a git host), Vault (a secret), Weather (a flow kind and an
// offer kind no client knows), a provider the admin gives, Lab (a status
// no client knows, with its own image icon), and the admin's tools picked for
// this person, listed read-only beneath their provider (`items`).
//   /providers/authorize?id=acme     the person entered the code (or was connected already): Acme Code connects
//   /providers/reset                 every provider as it started
//   /providers/failList[?on]         refuse the list while on
type J = any;

export interface ProvidersDeps {
  emit(frame: J): void;
  out(ws: any, text: string): void;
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

function initial(): J[] {
  return [
    {
      id: "acme",
      name: "Acme Code",
      description: "Your Acme Code account, for your projects",
      icon: { symbol: "code" },
      origin: "own",
      state: { status: "not_connected" },
      actions: ["connect"],
      offers: [
        { kind: "project_source", label: "Copy from Acme Code" },
        { kind: "git_host", hosts: ["code.acme.test"] },
      ],
    },
    {
      id: "vault",
      name: "Vault",
      description: "Secrets your agents can read",
      icon: { symbol: "key" },
      origin: "own",
      state: { status: "not_connected" },
      actions: ["connect"],
      offers: [],
    },
    {
      id: "weather",
      name: "Weather",
      description: "Forecasts for scheduled agents",
      icon: { symbol: "umbrella" },
      origin: "own",
      state: { status: "connecting", flow: { kind: "carrier_pigeon", roost: "north" } },
      actions: ["cancel", "teleport"],
      offers: [{ kind: "forecast", label: "Forecasts" }],
    },
    {
      id: "models",
      name: "Shared models",
      description: "Model access the admin gives you",
      icon: { symbol: "sparkles" },
      origin: "admin",
      state: { status: "shared", detail: "From Georgi" },
      actions: [],
      offers: [],
    },
    {
      id: "given-tools",
      name: "Tools from Georgi",
      icon: { symbol: "box" },
      origin: "admin",
      state: { status: "shared", detail: "4 from Georgi" },
      actions: [],
      offers: [],
      items: [
        { id: "mcp:almanac", title: "almanac", subtitle: "MCP server", status: "shared", detail: "Runs as Georgi", reload: true, actions: [] },
        { id: "skill:brewing", title: "brewing", subtitle: "Skill", status: "shared", detail: "Steeps, ferments, and bottles", actions: [] },
        { id: "skill:knots", title: "knots", subtitle: "Skill", status: "shared", detail: "Ties and unties them", actions: ["share", "levitate"] },
        { id: "skill:telescopes", title: "telescopes", subtitle: "Skill", status: "polishing", detail: "Being copied again", actions: [] },
        { id: "broken" },
      ],
    },
    {
      id: "lab",
      name: "Lab",
      icon: { image: LAB_ICON },
      origin: "own",
      state: { status: "hibernating", detail: "Asleep until Monday" },
      actions: [],
      offers: [],
    },
  ];
}

export function createProviders(d: ProvidersDeps) {
  let providers = initial();
  /** `/providers/failList?on`: the list is refused until turned off. */
  let failList = false;
  const of = (id: string) => providers.find((p) => p.id === id);
  const announce = () => d.emit({ type: "providers", version: 1, providers: structuredClone(providers) });
  const set = (p: J, state: J, actions: string[]) => {
    p.state = state;
    p.actions = actions;
    announce();
  };

  /** Answers `providers`; false for any other frame. */
  function handle(ws: any, frame: J): boolean {
    if (frame.type !== "providers") return false;
    const reply = (body: J) => setTimeout(() => d.out(ws, JSON.stringify({ type: "providers_result", request: frame.request, action: frame.action, ...body })), 200);
    const ok = (value: J = {}) => reply({ ok: true, value });
    const fail = (reason: string, message: string) => reply({ ok: false, uncertain: false, reason, message });
    if (frame.action === "list" && failList) return fail("unavailable", "Muxscope could not list the connections."), true;
    if (frame.action === "list") return ok({ version: 1, providers: structuredClone(providers) }), true;
    if (frame.action !== "call") return fail("invalid", "Unsupported providers action"), true;
    const { provider: id, action, args = {} } = frame.args ?? {};
    const p = of(String(id));
    if (!p) return fail("provider_unknown", `There is no ${id}.`), true;
    if (!p.actions.includes(action) && !(action === "list" && p.state.status === "connected") && !(action === "submit" && p.state.flow?.kind === "secret"))
      return fail("invalid", `${p.name} can't ${action} now.`), true;
    switch (action) {
      case "connect":
        if (p.id === "acme") set(p, { status: "connecting", flow: { kind: "device_code", code: "WDJB-MJHT", url: "https://code.acme.test/login/device", expires_ms: Date.now() + 15 * 60_000 } }, ["cancel"]);
        else if (p.id === "vault") set(p, { status: "connecting", flow: { kind: "secret", label: "Access token", placeholder: "vlt_…", help_url: "https://vault.acme.test/tokens" } }, ["cancel", "submit"]);
        else set(p, { status: "connecting", flow: { kind: "carrier_pigeon" } }, ["cancel"]);
        return ok(), true;
      case "cancel":
        set(p, { status: "not_connected" }, ["connect"]);
        return ok(), true;
      case "disconnect":
        set(p, { status: "not_connected", ...(p.id === "acme" ? { detail: "Acme Code keeps its grant until you revoke it there" } : {}) }, ["connect"]);
        return ok(), true;
      case "submit": {
        const secret = String(args.secret ?? "");
        if (!secret) return fail("invalid", "Enter the token."), true;
        if (secret === "wrong") return fail("refused", "Vault refused that token."), true;
        set(p, { status: "connected", account: "ops-bot" }, ["disconnect"]);
        return ok(), true;
      }
      case "list": {
        const query = String(args.query ?? "").toLowerCase();
        const now = Date.now();
        const items = REPOS.map((r, i) => ({ ...r, updated_ms: now - (i + 1) * 3 * 3_600_000 })).filter((r) => !query || r.title.toLowerCase().includes(query));
        setTimeout(() => ok({ items }), 150);
        return true;
      }
    }
    return fail("invalid", "Unsupported"), true;
  }

  function route(url: URL): Response | undefined {
    if (url.pathname === "/providers/failList") {
      failList = url.searchParams.has("on");
      return new Response(failList ? "failing" : "listing");
    }
    if (url.pathname === "/providers/reset") {
      providers = initial();
      failList = false;
      announce();
      return new Response("reset");
    }
    if (url.pathname === "/providers/authorize") {
      const p = of(url.searchParams.get("id") ?? "");
      if (!p) return new Response("no such provider", { status: 404 });
      set(p, { status: "connected", account: "wile-e", detail: "Expires in 8 hours" }, ["disconnect"]);
      return new Response("connected");
    }
    return undefined;
  }

  const reset = () => {
    providers = initial();
    failList = false;
  };
  return { handle, route, reset };
}
