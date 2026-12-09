// The mock's People and sharing (docs/dev/plans/sharing.md, "Mock fixture"):
// answers `people overview|add|connect|rename|master|update|remove_plan|remove`
// and `sharing set|sources|search` from fixtures/kit/people_overview.json,
// applies `sharing set` to the store's entries, and recomputes every resolved
// list, `line`, and `on` with the resolver's rules; each change pushes
// `people_overview`. iOS's mock reads the same file.
//   /people/fixture            the store's entries and the overview now
//   /people/address?name=boris&state=live|fix|offline
//   /people/status?name=cleo&state=online|offline
import kitFixture from "../../fixtures/kit/people_overview.json";
import { custom } from "./custom";

type J = any;

export interface PeopleDeps {
  emit(frame: J): void;
  later(fn: () => void, ms: number): void;
  /** Starts a job with these steps, as the sharing mock's other jobs run; `done` gets the job when it ends well. */
  startJob(kind: string, target: string, steps: string[], done?: (job: J) => void, title?: string): J;
  /** Whether this device is the admin's. */
  admin(): boolean;
  /** The next `sharing set` is refused, once. */
  takeRefusal(): boolean;
}

const KIND_ORDER = ["claude", "codex", "agy", "git", "voice", "skill", "mcp", "vault", "item"];
const BASIC_TITLE: Record<string, string> = { claude: "Claude", codex: "Codex", agy: "Antigravity", git: "Git", voice: "Voice" };
const BASIC_DETAIL: Record<string, string> = { claude: "Your login, through you", codex: "Your ChatGPT login, from the coordinator", agy: "Your Google login, from the coordinator", git: "git.example.dev, github.com", voice: "Transcription and reading aloud" };
const kindOf = (what: string) => (isClaude(what) ? "claude" : what.includes(":") ? what.slice(0, what.indexOf(":")) : what);
/** The worker's `[claude] login` in the mock: the coordinator's. */
const DEFAULT_LOGIN = "coordinator";
/** Claude from any source: `claude`, `claude@own`, `claude@coordinator`. */
const isClaude = (what: string) => what === "claude" || what.startsWith("claude@");
const claudeSource = (what: string | undefined) => (what?.startsWith("claude@") ? what.slice(7) : undefined);
/** The host's agents and my own sandbox projects always have my Claude: only its source is listed. */
const alwaysClaude = (to: string) => to === "host" || (to.startsWith("project:") && !to.slice(8).includes("/"));
const claudeDetail = (login: J) => (login.uses === "own" ? "Your login, from this worker" : "Your login, from the coordinator");
const ADD_STEPS = ["record", "units", "folder", "worker", "serve", "ready", "image", "master"];
const UPDATE_STEPS = ["image", "units", "folder", "restart", "sandboxes"];
const REMOVE_STEPS = ["removing", "serve", "sandboxes", "worker", "targets", "folder", "forget"];

export function createPeople(d: PeopleDeps) {
  /** The fixture, or the world's people in its place. */
  let fixture: J = kitFixture;
  let entries: { to: string; what: string }[] = [];
  let overview: J;
  /** Item titles and details by `what`, from everything the fixture names. */
  const catalog = new Map<string, { title: string; detail: string }>();
  /** Items a target's sandbox has its own of: `to` → what → detail. */
  const own = new Map<string, Map<string, string>>();
  /** Claude items waiting for these projects' restart, by `to`. */
  let restarts = new Map<string, string[]>();
  let last = "";

  function reset() {
    fixture = custom.people?.(structuredClone(kitFixture)) ?? kitFixture;
    entries = structuredClone(fixture.entries);
    overview = structuredClone(fixture.overview);
    restarts = new Map();
    last = "";
    catalog.clear();
    own.clear();
    const note = (i: J) => i?.what && !catalog.has(i.what) && catalog.set(i.what, { title: i.title, detail: i.detail ?? "" });
    for (const p of [overview.everyone.sharing, ...Object.values(overview.projects), ...overview.people.flatMap((p: J) => [p.sharing, ...Object.values(p.project_sharing)])]) for (const i of p as J[]) note(i);
    for (const [to, kinds] of Object.entries(fixture.sources as J)) {
      for (const list of Object.values(kinds as J)) {
        for (const i of list as J[]) {
          if (i.state === "ok" || i.state === "refused" || i.state === "failed" || i.state === "locked") note(i);
          if (i.state === "own") (own.get(to) ?? own.set(to, new Map()).get(to)!).set(i.what, i.detail);
        }
      }
    }
    for (const i of fixture.search as J[]) note(i);
    recompute();
  }

  const titleOf = (what: string) => BASIC_TITLE[what] ?? catalog.get(what)?.title ?? what.slice(what.indexOf(":") + 1);
  const detailOf = (what: string) => BASIC_DETAIL[what] ?? catalog.get(what)?.detail ?? "";

  /**
   * The resolver: Everyone's, then the owner person's, then the target's own; each item with every source.
   * The host's agents take only their own entries. Claude is one item whatever its source, the narrowest
   * level naming one winning; my own agents and projects always have it, listed first with only its source.
   */
  function resolve(to: string): J[] {
    const layers: [string, string][] = to === "host" ? [["host", "project"]] : [["everyone", "everyone"]];
    let project = false;
    if (to.startsWith("person:")) layers.push([to, "person"]);
    if (to.startsWith("project:")) {
      project = true;
      const name = to.slice(8);
      if (name.includes("/")) layers.push([`person:${name.slice(0, name.indexOf("/"))}`, "person"]);
      layers.push([to, "project"]);
    }
    const mineProject = project && !to.slice(8).includes("/");
    const always = alwaysClaude(to);
    const found = new Map<string, J>();
    let claude: string | undefined;
    for (const [target, source] of layers) {
      for (const e of entries.filter((e) => e.to === target)) {
        const kind = kindOf(e.what);
        // A project has no apps (no Voice); mine always have my Git.
        if (project && (kind === "voice" || (mineProject && kind === "git"))) continue;
        // My own projects' and agents' Claude source is their own, never Everyone's.
        if (kind === "claude" && always && target !== to) continue;
        if (kind === "claude" && (claude === undefined || claudeSource(e.what))) claude = e.what;
        const key = kind === "claude" ? "claude" : e.what;
        const item = found.get(key) ?? { what: e.what, kind, title: titleOf(key), detail: detailOf(key), sources: [], here: false, state: "ok", restart: [] };
        if (!item.sources.includes(source)) item.sources.push(source);
        if (target === to) item.here = true;
        found.set(key, item);
      }
    }
    const login = loginOf(to, claudeSource(claude));
    for (const item of found.values()) {
      const theirs = own.get(to)?.get(item.what);
      if (theirs) Object.assign(item, { state: "own", detail: theirs });
      if (item.kind === "codex" || item.kind === "agy") item.detail = `Your ${item.kind === "codex" ? "ChatGPT" : "Google"} login, from ${login.uses === "own" ? "this worker" : "the coordinator"}`;
      if (item.kind === "claude") Object.assign(item, { what: claude, detail: claudeDetail(login), restart: restarts.get(to) ?? [], login });
    }
    if (always) found.delete("claude");
    const list = [...found.values()].sort((a, b) => KIND_ORDER.indexOf(a.kind) - KIND_ORDER.indexOf(b.kind) || a.title.localeCompare(b.title));
    if (always) list.unshift({ what: "claude", kind: "claude", title: "Claude", detail: claudeDetail(login), sources: [], here: false, always: true, state: "ok", restart: [], login });
    return list;
  }

  /** A Claude item's `login`: the mock's worker is joined to a coordinator, so there is a choice. */
  function loginOf(to: string, named: string | undefined): J {
    const here = claudeSource(entries.find((e) => e.to === to && isClaude(e.what))?.what);
    return { uses: named ?? DEFAULT_LOGIN, ...(here ? { here } : {}), default: DEFAULT_LOGIN, choose: true };
  }

  function line(items: J[], projects?: number): string {
    const titles = items.slice(0, 3).map((i) => i.title);
    const more = items.length > 3 ? [`${items.length - 3} more`] : [];
    const owned = projects ? [`${projects} project${projects === 1 ? "" : "s"}`] : [];
    return [...titles, ...more, ...owned].join(" · ");
  }

  /** Every resolved list, line, and share mark, from the entries and the people and projects as they are. */
  function recompute() {
    overview.everyone.sharing = resolve("everyone");
    overview.everyone.line = line(overview.everyone.sharing);
    overview.host = { sharing: resolve("host") };
    for (const p of overview.me.projects as J[]) if (p.sandbox) overview.projects[p.name] = resolve(`project:${p.name}`);
    for (const p of overview.people as J[]) {
      p.sharing = resolve(`person:${p.name}`);
      const theirs = (p.projects as J[]).filter((q) => q.owner === p.name);
      p.project_sharing = Object.fromEntries(theirs.map((q) => [q.name, resolve(`project:${p.name}/${q.name}`)]));
      p.line = line(p.sharing, theirs.length);
    }
    const mine = overview.me.projects as J[];
    const shared = mine.filter((p) => p.shared_with.length);
    const withWhom = [...new Set(shared.flatMap((p) => p.shared_with.map((s: J) => s.display_name)))];
    overview.me.line = [`${mine.length} project${mine.length === 1 ? "" : "s"}`, shared.length ? `${shared.length} shared${withWhom.length === 1 ? ` with ${withWhom[0]}` : ""}` : ""].filter(Boolean).join(" · ");
  }

  /** Pushes the overview to every device when it changed, as the app plugin does. */
  function push() {
    recompute();
    const value = JSON.stringify(view());
    if (value === last) return;
    last = value;
    d.emit({ type: "people_overview", value: JSON.parse(value) });
  }

  /** The overview this device reads: the admin's, or Ana's on her own Vendetta. */
  function view(): J {
    return d.admin() ? overview : fixture.person_view;
  }

  const person = (name: string) => (overview.people as J[]).find((p) => p.name === name);
  const projectOf = (to: string): { owner?: J; name: string } | undefined => {
    const name = to.slice(8);
    if (!name.includes("/")) return (overview.me.projects as J[]).some((p) => p.name === name && p.sandbox) ? { name } : undefined;
    const owner = person(name.slice(0, name.indexOf("/")));
    const project = name.slice(name.indexOf("/") + 1);
    return owner?.projects.some((q: J) => q.owner === owner.name && q.name === project) ? { owner, name: project } : undefined;
  };

  /** `sharing set`, by the store's rules. */
  function set(args: J): { ok: true; value: J } | { ok: false; reason: string; message: string } {
    const no = (reason: string, message: string) => ({ ok: false as const, reason, message });
    const to = String(args.to ?? "");
    let what = String(args.what ?? "");
    const on = args.on === true;
    const kind = kindOf(what);
    if (!KIND_ORDER.includes(kind) || (kind !== what && !what.slice(kind.length + 1))) return no("sharing_unknown", `sharing_unknown: nothing called ${what}`);
    if (to.startsWith("person:")) {
      if (!person(to.slice(7))) return no("sharing_unknown", `sharing_unknown: no person ${to.slice(7)}`);
    } else if (to.startsWith("project:")) {
      const project = projectOf(to);
      if (!project) return no(to.slice(8).includes("/") ? "sharing_unknown" : "not_sandbox", `${to.slice(8).includes("/") ? "sharing_unknown" : "not_sandbox"}: ${to.slice(8)} is no sandbox project`);
      if (kind === "voice" || (!project.owner && kind === "git")) return no("sharing_not_here", `sharing_not_here: ${BASIC_TITLE[kind]} can't be set on a project`);
    } else if (to === "host") {
      // My own agents here always have my Codex and Google logins.
      if (!["claude", "skill", "mcp", "tool"].includes(kind)) return no("sharing_not_here", "sharing_not_here: your own agents take skills, MCP tools, and Claude's source only");
    } else if (to !== "everyone") return no("sharing_unknown", `sharing_unknown: no target ${to}`);
    if (to === "person:cleo" && what === "mcp:brave" && on) return no("sharing_busy", "sharing_busy: the sharing store is busy; try again");
    if (on && d.takeRefusal()) return no("sharing_busy", "sharing_busy: the sharing store is busy; try again");
    // Vaults and items may be named by name; the store keeps ids.
    if (kind === "vault" || kind === "item") {
      const byName = [...catalog.entries()].find(([w, c]) => kindOf(w) === kind && `${kind}:pass://${c.title}` === what);
      if (byName) what = byName[0];
    }
    if (on && kind !== "claude" && kind !== what && !catalog.has(what)) return no("sharing_unknown", `sharing_unknown: you have no ${what.slice(kind.length + 1)}`);
    const sources = (fixture.sources as J).everyone?.[kind === "item" ? "vault" : kind] as J[] | undefined;
    const source = sources?.find((s) => s.what === what);
    if (on && source && source.state !== "ok") return no("sharing_unknown", `sharing_unknown: ${source.title} can't be shared`);
    if (kind === "claude") {
      // Claude from any source is one entry; my own agents and projects always have it, so plain
      // `claude` there clears the source chosen.
      entries = entries.filter((e) => !(e.to === to && isClaude(e.what)));
      if (on && !(alwaysClaude(to) && what === "claude")) entries.push({ to, what });
    } else {
      const at = entries.findIndex((e) => e.to === to && e.what === what);
      if (on && at < 0) entries.push({ to, what });
      if (!on && at >= 0) entries.splice(at, 1);
    }
    // Claude on a person or a person's project waits for their running projects' restart.
    if (kind === "claude") {
      const running = to.startsWith("person:") ? (person(to.slice(7))?.projects as J[] | undefined)?.filter((q) => q.owner === to.slice(7) && q.state === "running").map((q) => q.name) : projectOf(to)?.owner ? [projectOf(to)!.name] : [];
      if (on && running?.length) restarts.set(to, running);
      else restarts.delete(to);
    }
    push();
    return { ok: true, value: { entry: { to, what }, on, reloads: kind === "mcp" ? [{ name: to, sessions: 0 }] : [] } };
  }

  /**
   * `sharing login`: where `to`'s Claude login comes from, named on its own entry. A target with its
   * own Claude entry gets the source replaced; one that inherits Claude gets an entry naming it;
   * `default` drops the source, and on the host or my own projects the entry.
   */
  function login(args: J): { ok: true; value: J } | { ok: false; reason: string; message: string } {
    const to = String(args.to ?? "");
    const login = String(args.login ?? "");
    if (!["own", "coordinator", "default"].includes(login)) return { ok: false, reason: "sharing_unknown", message: `sharing_unknown: Claude's source is own or coordinator, not "${login}"` };
    const known = to === "everyone" || to === "host" || (to.startsWith("person:") && !!person(to.slice(7))) || (to.startsWith("project:") && !!projectOf(to));
    if (!known) return { ok: false, reason: "sharing_unknown", message: `sharing_unknown: no target ${to}` };
    const source = login === "default" ? undefined : login;
    const what = source ? `claude@${source}` : "claude";
    const at = entries.findIndex((e) => e.to === to && isClaude(e.what));
    if (!source && alwaysClaude(to)) entries = entries.filter((e) => !(e.to === to && isClaude(e.what)));
    else if (at >= 0) entries[at] = { to, what };
    else if (source) entries.push({ to, what });
    push();
    return { ok: true, value: { entry: { to, what }, login } };
  }

  function sources(args: J): J {
    const to = String(args.to ?? "everyone");
    const kind = String(args.kind ?? "");
    const base = ((fixture.sources as J).everyone?.[kind] ?? []) as J[];
    const resolved = resolve(to);
    return {
      plugin: "running",
      items: base.map((b) => {
        const item = resolved.find((i) => i.what === b.what);
        const theirs = own.get(to)?.get(b.what);
        return { ...b, ...(theirs ? { state: "own", detail: theirs } : {}), on: !!item, sources: item?.sources ?? [] };
      }),
    };
  }

  function search(args: J): J {
    const query = String(args.query ?? "").toLowerCase();
    const resolved = resolve(String(args.to ?? "everyone"));
    const limit = Math.min(50, Number(args.limit) || 20);
    return { items: (fixture.search as J[]).filter((i) => i.title.toLowerCase().includes(query)).slice(0, limit).map((i) => ({ ...i, on: resolved.some((r) => r.what === i.what) })) };
  }

  function connect(name: string): J | undefined {
    const known = (fixture.connect as J)[name];
    if (known) return known;
    const p = person(name);
    if (!p) return undefined;
    const code = (name.toUpperCase() + "XXXXXX").slice(0, 3) + "-" + "7Q2";
    return { url: p.address.url, code, qr: `${p.address.url}#pair=${code}`, expires_ms: Date.now() + 600_000, invite: `Open ${p.address.url} and enter ${code}.` };
  }

  /** Answers a `people` action other than `list`, or a `sharing` one; undefined for anything else. */
  function handle(kind: string, action: string, args: J): { ok: true; value: J } | { ok: false; reason: string; message: string } | undefined {
    const ok = (value: J = {}) => ({ ok: true as const, value });
    const no = (reason: string, message: string) => ({ ok: false as const, reason, message });
    if (kind === "people" && action === "overview") return ok(view());
    if (kind !== "people" && kind !== "sharing") return undefined;
    if (!d.admin()) return no("admin_only", "admin_only: only the admin's devices can do this");
    if (kind === "sharing") {
      if (action === "set") return set(args);
      if (action === "login") return login(args);
      if (action === "sources") return ok(sources(args));
      if (action === "search") return ok(search(args));
      return no("invalid", "invalid: unknown sharing action");
    }
    const name = String(args.name ?? "");
    const p = person(name);
    switch (action) {
      case "add": {
        if (!/^[a-z][a-z0-9_-]{0,31}$/.test(name)) return no("invalid", "invalid: a name is lowercase letters, digits, dashes, and underscores, starting with a letter");
        // Retry reruns an add that failed: each step checks before it acts.
        const retry = p?.status === "setting_up" && p.setup?.state === "failed";
        if (retry) overview.people = overview.people.filter((x: J) => x.name !== name);
        if ((p && !retry) || name === overview.me.name) return no("exists", `exists: ${name} is already here`);
        const display = String(args.display_name ?? "") || name[0].toUpperCase() + name.slice(1);
        const url = `https://vendetta-${name}.example.ts.net/`;
        const added: J = { name, display_name: display, status: "setting_up", setup: null, outdated: false, master: true, master_off_confirm: fixture.overview.people[0].master_off_confirm, address: { state: "offline", url }, fix: null, account: null, line: "", projects: [], project_sharing: {}, sharing: [] };
        const job = d.startJob("people_add", name, ADD_STEPS, (done) => {
          Object.assign(added, { status: "online", setup: null, address: { state: "live", url } });
          const code = "K2Q-" + name.slice(0, 3).toUpperCase().padEnd(3, "X");
          done.connect = { url, code, qr: `${url}#pair=${code}`, expires_ms: Date.now() + 600_000, invite: `Open ${url} and enter ${code}.` };
          push();
        }, `Adding ${display}`);
        added.setup = { job: job.id, step: null, state: "running" };
        overview.people.push(added);
        for (const what of ["claude", "git", "voice"]) if (!entries.some((e) => e.to === `person:${name}` && e.what === what)) entries.push({ to: `person:${name}`, what });
        push();
        return ok({ job });
      }
      case "connect": {
        if (!p) return no("unknown", `unknown: no person ${name}`);
        if (p.status !== "online") return no("peer_unreachable", `peer_unreachable: ${p.display_name}'s Vendetta is not reachable`);
        return ok(connect(name));
      }
      case "rename": {
        if (!p) return no("unknown", `unknown: no person ${name}`);
        const display = String(args.display_name ?? "").trim();
        if (!display || display.length > 40 || /["\n\r]/.test(display)) return no("invalid", "invalid: 1 to 40 characters, no quotes");
        p.display_name = display;
        for (const q of overview.me.projects as J[]) for (const s of q.shared_with) if (s.person === name) s.display_name = display;
        push();
        return ok({ name, display_name: display });
      }
      case "master": {
        if (!p) return no("unknown", `unknown: no person ${name}`);
        const job = d.startJob("people_update", name, UPDATE_STEPS, () => push(), `Turning ${p.display_name}'s Master ${args.on ? "on" : "off"}`);
        p.master = args.on === true;
        push();
        return ok({ job });
      }
      case "update": {
        if (args.name && !p) return no("unknown", `unknown: no person ${name}`);
        const job = d.startJob("people_update", args.name ? name : "all", UPDATE_STEPS, () => {
          for (const q of overview.people as J[]) if (!args.name || q.name === name) q.outdated = false;
          push();
        });
        return ok({ job });
      }
      case "remove_plan": {
        if (!p) return no("unknown", `unknown: no person ${name}`);
        return ok({ plan: JSON.stringify({ name, projects: p.projects.length }), lines: [`${p.display_name}'s folder goes: their chats, paired devices, and their projects' clones`, `Their workers: vendetta-person-schedule@${name}.service`, ...p.projects.filter((q: J) => q.owner === name).map((q: J) => `Sandbox ${q.name}: sandbox vendetta.${name}.${q.name}`)] });
      }
      case "remove": {
        let plan: J;
        try {
          plan = JSON.parse(String(args.plan));
        } catch {
          return no("invalid", "invalid: unreadable removal plan");
        }
        const q = person(plan.name);
        if (!q || q.projects.length !== plan.projects) return no("changed", "changed: what removing them takes changed; review it again");
        q.status = "removing";
        const job = d.startJob("people_remove", q.name, REMOVE_STEPS, () => {
          overview.people = overview.people.filter((x: J) => x.name !== q.name);
          entries = entries.filter((e) => e.to !== `person:${q.name}` && !e.to.startsWith(`project:${q.name}/`));
          for (const m of overview.me.projects as J[]) m.shared_with = m.shared_with.filter((s: J) => s.person !== q.name);
          push();
        });
        push();
        return ok({ job });
      }
    }
    return no("invalid", "invalid: unknown people action");
  }

  /** A job's step moved: a person being set up shows it. */
  function jobStep(job: J) {
    if (job.kind !== "people_add") return;
    const p = person(job.target);
    if (!p || !p.setup) return;
    p.setup = { job: job.id, step: job.step ?? null, state: job.state, ...(job.error ? { error: job.error.split("\n")[0] } : {}) };
    push();
  }

  /** `shares share|unshare|leave` on the fixture's projects; true when it was one of them. */
  function share(action: string, args: J): J | undefined {
    if (action === "share") {
      const project = (overview.me.projects as J[]).find((p) => p.name === args.project);
      const p = person(String(args.person ?? ""));
      if (!project || !p) return undefined;
      if (!project.sandbox) return { ok: false, reason: "not_sandbox", message: "not_sandbox: only a sandbox project can be shared" };
      if (project.shared_with.some((s: J) => s.person === p.name)) return { ok: false, reason: "exists", message: `exists: ${project.name} is already shared with ${p.display_name}` };
      const id = `s-${project.name}-${p.name}`;
      project.shared_with.push({ person: p.name, display_name: p.display_name, share: id });
      p.projects.push({ name: project.name, owner: "me", share: id, state: project.state ?? "running" });
      push();
      return { ok: true, value: { id } };
    }
    const id = String(args.id ?? "");
    if (action === "unshare") {
      const project = (overview.me.projects as J[]).find((p) => p.shared_with.some((s: J) => s.share === id));
      if (!project) return undefined;
      const s = project.shared_with.find((x: J) => x.share === id);
      project.shared_with = project.shared_with.filter((x: J) => x.share !== id);
      const p = person(s.person);
      if (p) p.projects = p.projects.filter((q: J) => q.share !== id);
      push();
      return { ok: true, value: {} };
    }
    if (action === "leave") {
      for (const p of overview.people as J[]) {
        const q = p.projects.find((x: J) => x.share === id && x.owner === p.name);
        if (!q) continue;
        delete q.share;
        q.shared_with_me = false;
        push();
        return { ok: true, value: {} };
      }
    }
    return undefined;
  }

  /** Answers `/people/…`; undefined for any other path. */
  function route(url: URL): Response | undefined {
    if (!url.pathname.startsWith("/people/")) return undefined;
    const q = (name: string) => url.searchParams.get(name) ?? "";
    switch (url.pathname) {
      case "/people/fixture":
        return Response.json({ entries, overview: view() });
      case "/people/address": {
        const p = person(q("name"));
        if (!p) return new Response("no such person", { status: 404 });
        p.address.state = q("state") || "live";
        if (p.address.state !== "fix") p.fix = null;
        push();
        return new Response(p.address.state);
      }
      case "/people/status": {
        const p = person(q("name"));
        if (!p) return new Response("no such person", { status: 404 });
        p.status = q("state") || "online";
        push();
        return new Response(p.status);
      }
    }
    return new Response("Not found", { status: 404 });
  }

  reset();
  return { reset, handle, share, jobStep, route, push };
}
