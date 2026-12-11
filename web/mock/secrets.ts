// Secrets: the worker's Secrets settings page, as crates/secrets/src/page.rs builds it
// (docs/dev/plugin-ui-secrets.md), published as plugin `vendetta` in the
// `settings` slot from made-up secret_* data: a config change waiting for
// Confirm, the providers, the vaults agents see, saves without asking, YOLO and
// allow entries (config's read-only), grants with Revoke, the chat plugins that
// approve, and the Activity. Never a value: there are none here to show.
//   /secrets/reset               everything as it started
//   /secrets/pending[?off]       a config change waiting for Confirm, or none
//   /secrets/provider?state=S    the provider's state: ready, locked, signed_out, error, none
//   /secrets/other[?off]         another plugin's settings row ("Backups", plugin `backup`, its page an ask with a multi-line field)
//   /secrets/shared[?off]        a joined worker's sources (docs/dev/plugin-ui-settings.md, "Where a value comes from"):
//                                Telegram from the coordinator (Override here), Discord set here over a shared value
//                                (Reset to shared), YOLO the default
//   /secrets-actions             the page actions taken, in order
import { add, messages } from "./world";
import { change, emit, out } from "./engine";

type J = any;

const HOUR = 3600_000;
const SCHEME = "pass";

interface World {
  /** `none`: no password manager plugin runs. */
  provider: { state: string; account?: string };
  vaults: { id: string; name: string; writable: boolean }[];
  /** Vault ids agents see and save to without asking, the apps' and config's apart. */
  agentVaults: Set<string>;
  configVaults: Set<string>;
  saveVaults: Set<string>;
  configSaves: Set<string>;
  yolo: boolean;
  allow: { item: string; title: string; field?: string; projects: string[]; config: boolean }[];
  grants: { id: string; items: string; who: string; once?: boolean; expires?: number }[];
  approvals: { platform: string; label: string; on: boolean }[];
  pending: boolean;
  /** Where each approval's value comes from on a joined worker (`/secrets/shared`), by platform; none: not joined. */
  sources?: Record<string, "coordinator" | "here">;
  /** The coordinator's shared value of each, which Reset to shared takes again. */
  shared?: Record<string, boolean>;
  /** Another plugin's settings row beside the worker's (`/secrets/other`). */
  other: boolean;
  /** `who`: an agent's title (its words, quoted), "You", "You · Telegram", or a config read's "telegram · token". */
  audit: { seq: number; at: number; title: string; who: string; agent?: boolean; project?: string; how?: string; program?: string; reason?: string; outcome: string }[];
}

function initial(): World {
  const now = Date.now();
  return {
    provider: { state: "ready", account: "owner@example.test" },
    vaults: [
      { id: "v-agents", name: "Agents", writable: true },
      { id: "v-vendetta", name: "Vendetta", writable: true },
      { id: "v-personal", name: "Personal", writable: true },
      { id: "v-family", name: "Family", writable: false },
    ],
    agentVaults: new Set(["v-agents"]),
    configVaults: new Set(["v-vendetta"]),
    saveVaults: new Set(["v-agents"]),
    configSaves: new Set(),
    yolo: false,
    allow: [
      { item: "pass://Agents/npm token", title: "npm token", field: "token", projects: ["vendetta"], config: false },
      { item: "pass://Vendetta/Telegram bot", title: "Telegram bot", projects: [], config: true },
    ],
    grants: [
      { id: "g-1", items: "GitHub PAT · password", who: "Release · this session" },
      { id: "g-2", items: "Cloudflare deploy · password", who: "vendetta · project", expires: now + 6 * HOUR },
      { id: "g-3", items: "Saves to Agents", who: "Deploy bot · this session" },
      { id: "g-4", items: "Postgres admin · password", who: "Migrate · once", once: true },
    ],
    approvals: [
      { platform: "telegram", label: "Telegram", on: true },
      { platform: "discord", label: "Discord", on: false },
    ],
    pending: true,
    other: false,
    audit: [
      { seq: 7, at: now - 3 * 60_000, title: "Read GitHub PAT", who: "Release notes", agent: true, project: "vendetta", how: "session", program: "gh", reason: "publish v1.2", outcome: "ok" },
      { seq: 6, at: now - 40 * 60_000, title: "Allowed GitHub PAT", who: "You · Telegram", how: "session", outcome: "ok" },
      { seq: 5, at: now - 55 * 60_000, title: "Denied Personal email", who: "You", project: "web", outcome: "secrets_denied" },
      { seq: 4, at: now - 2 * HOUR, title: "Saved Cloudflare deploy", who: "Deploy bot", agent: true, project: "vendetta", how: "allowed", outcome: "ok" },
      { seq: 3, at: now - 5 * HOUR, title: "Read Telegram bot", who: "telegram · token", how: "config", outcome: "ok" },
      { seq: 2, at: now - 7 * HOUR, title: "Read Postgres admin", who: "Migrate", agent: true, project: "infra", how: "once", program: "psql", outcome: "secrets_locked" },
      { seq: 1, at: now - 26 * HOUR, title: "Changed what agents may use", who: "You", outcome: "ok" },
    ],
  };
}

let world = initial();
/** Every page action taken, in order: `{action, args}`. */
export const secretsActions: J[] = [];
export const secretsHooks = { changed: () => {} };

export function resetSecrets() {
  world = initial();
  secretsActions.length = 0;
  answeredLengths.length = 0;
}

/** An outcome's code in the page's words, as the worker's `outcome_word` has them. */
const OUTCOME: Record<string, string> = { secrets_denied: "denied", secrets_expired: "expired", secrets_locked: "locked", secrets_signed_out: "signed out", secrets_not_found: "not found", secrets_failed: "failed" };

const STATUS: Record<string, { text: string; tone: string }> = {
  ready: { text: "Ready", tone: "ok" },
  locked: { text: "Locked", tone: "ask" },
  signed_out: { text: "Signed out", tone: "ask" },
  error: { text: "Error", tone: "alarm" },
};

/** The switches' and rows' keys hash their identity, as the worker's do. */
const keyOf = (text: string) => [...text].reduce((h, c) => (h * 31 + c.charCodeAt(0)) >>> 0, 7).toString(16);

/** The settings rows: the worker's Secrets, and another plugin's when switched on. */
export const settingsContributions = (): J[] => [secretsContribution(), ...(world.other ? [{ plugin: "backup", id: "backups", slot: "settings", label: "Backups", icon: { symbol: "box" }, order: 20, on: { page: "backups" } }] : [])];

export const secretsContribution = (): J => ({
  plugin: "vendetta",
  id: "secrets",
  slot: "settings",
  label: "Secrets",
  icon: { symbol: "key" },
  ...(world.pending ? { badge: 1 } : {}),
  on: { page: "secrets" },
});

/** Another plugin's settings page (`/secrets/other`): an ask whose multi-line field starts with what the plugin holds. */
export function backupsPage(): J {
  return {
    title: "Backups",
    root: "top",
    nodes: {
      top: { kind: "stack", axis: "column", children: ["head", "skip"] },
      head: { kind: "header", title: "Backups", subtitle: "Nightly to the NAS" },
      skip: {
        kind: "button",
        label: "Edit what to skip",
        style: "secondary",
        on: { action: "skip" },
        ask: {
          title: "What to skip",
          text: "One path or pattern a line.",
          fields: [{ id: "skip", label: "Skipped", kind: "multiline", value: "node_modules\ntarget" }],
          choices: [{ label: "Save", style: "primary", on: { action: "skip" } }],
        },
      },
    },
  };
}

export function secretsPage(): J {
  const nodes: Record<string, J> = {};
  const top: string[] = ["head"];
  const running = world.provider.state !== "none";
  const ready = world.provider.state === "ready";
  const providerState = running ? `Proton Pass ${(STATUS[world.provider.state]?.text ?? world.provider.state).toLowerCase()}` : "No password manager running";
  const grants = `${world.grants.length} ${world.grants.length === 1 ? "grant" : "grants"}`;
  nodes.head = { kind: "header", title: "Secrets", subtitle: world.pending ? "Config changes wait for you" : [providerState, world.yolo ? "YOLO on" : "", grants].filter(Boolean).join(" · ") };

  if (world.pending) {
    const rows = ["confirm:0", "confirm:1", "confirm:2"];
    nodes.confirm = { kind: "section", title: "Waiting for you", children: ["confirm:note", ...rows, "confirm:button"] };
    nodes["confirm:note"] = { kind: "text", style: "caption", text: "config.toml changed what agents and plugins may read. It applies once you confirm." };
    nodes["confirm:0"] = { kind: "toggle_row", title: "Agents see Vendetta", detail: "pass://Vendetta" };
    nodes["confirm:1"] = { kind: "toggle_row", title: "telegram · token", detail: "pass://Vendetta/Telegram bot" };
    nodes["confirm:2"] = { kind: "toggle_row", title: "proton-pass serves pass://", detail: "vendetta-proton-pass" };
    nodes["confirm:button"] = {
      kind: "button",
      label: "Confirm",
      style: "primary",
      on: { action: "confirm", args: { hash: "h-1" } },
      ask: { title: "Confirm config.toml?", text: "Agents see the Vendetta vault, and the Telegram plugin reads pass://Vendetta/Telegram bot from its next start.", choices: [{ label: "Confirm", style: "primary", on: { action: "confirm", args: { hash: "h-1" } } }] },
    };
    top.push("confirm");
  }

  nodes.providers = { kind: "section", title: "Password managers", children: [] };
  if (running) {
    const status = STATUS[world.provider.state] ?? { text: world.provider.state, tone: "alarm" };
    nodes.providers.children.push(`provider:${SCHEME}`);
    nodes[`provider:${SCHEME}`] = { kind: "toggle_row", title: "Proton Pass", detail: [ready ? world.provider.account : undefined, `${SCHEME}://`].filter(Boolean).join(" · "), status: status.text, tone: status.tone };
  } else {
    nodes.providers.children.push("providers:empty");
    nodes["providers:empty"] = { kind: "empty", title: "No password manager", text: "Proton Pass is off: its plugin has no table in config.toml." };
  }
  top.push("providers");

  // Every credential by name, as the worker's Credentials section lists them.
  nodes.credentials = { kind: "section", title: "Credentials", children: ["cred:ref:telegram", "cred:cmd:speech", "cred:item:github", "cred:item:grafana"] };
  nodes["cred:ref:telegram"] = { kind: "toggle_row", title: "telegram · token", detail: "pass://Vendetta/Telegram bot", status: "config" };
  nodes["cred:cmd:speech"] = { kind: "toggle_row", title: "speech · narration.api_key", detail: "Read by a command in config", status: "config" };
  nodes["cred:item:github"] = { kind: "toggle_row", title: "GitHub PAT", detail: "Agents · login", status: "vault" };
  nodes["cred:item:grafana"] = { kind: "toggle_row", title: "Grafana API key", detail: "Agents · custom", status: "vault" };
  top.push("credentials");

  if (ready) {
    nodes.vaults = { kind: "section", title: "Vaults agents see", children: [] };
    for (const v of world.vaults) {
      const key = `vault:${SCHEME}:${v.id}`;
      const config = world.configVaults.has(v.id);
      const on = config || world.agentVaults.has(v.id);
      nodes.vaults.children.push(key);
      nodes[key] = { kind: "toggle_row", title: v.name, detail: v.writable ? "Proton Pass" : "Proton Pass · read only", value: on, ...(config ? { locked: true, status: "in config" } : {}), on: { action: "agents_see", args: { scheme: SCHEME, vault: v.id, name: v.name, on: !on } } };
    }
    top.push("vaults");

    const writable = world.vaults.filter((v) => v.writable && (world.agentVaults.has(v.id) || world.configVaults.has(v.id)));
    if (writable.length) {
      nodes.saves = { kind: "section", title: "Saves without asking", children: [] };
      for (const v of writable) {
        const key = `save:${SCHEME}:${v.id}`;
        const config = world.configSaves.has(v.id);
        const on = config || world.saveVaults.has(v.id);
        nodes.saves.children.push(key);
        nodes[key] = { kind: "toggle_row", title: v.name, detail: "New items agents save here", value: on, ...(config ? { locked: true, status: "in config" } : {}), on: { action: "save_vault", args: { scheme: SCHEME, vault: v.id, name: v.name, on: !on } } };
      }
      top.push("saves");
    }
  }

  nodes.free = { kind: "section", title: "Without asking", children: ["yolo"] };
  nodes.yolo = {
    kind: "toggle_row",
    title: "YOLO",
    ...(world.sources ? { source: "default" } : {}),
    detail: "Every read and save agents ask for in the vaults they see, without asking you. Still audited.",
    value: world.yolo,
    on: { action: "yolo", args: { on: !world.yolo } },
    ...(world.yolo ? {} : { ask: { title: "Turn on YOLO?", text: "Agents get every secret they ask for in the vaults they see, with no card to approve.", note: "Each read still shows in Activity.", choices: [{ label: "Turn on YOLO", style: "destructive", on: { action: "yolo", args: { on: true } } }] } }),
  };
  for (const a of world.allow) {
    const key = `allow:${keyOf(a.item + a.projects.join(","))}`;
    nodes.free.children.push(key);
    nodes[key] = {
      kind: "toggle_row",
      title: a.title,
      detail: [a.item, a.field ?? "every field", a.projects.length ? a.projects.join(", ") : "every project"].join(" · "),
      ...(a.config
        ? { status: "in config" }
        : { actions: [{ label: "Remove", aria: `Remove ${a.title}`, on: { action: "allow_remove", args: { item: a.item, projects: a.projects } }, ask: { title: `Remove ${a.title}?`, text: "Agents ask for it again.", choices: [{ label: "Remove", style: "destructive", on: { action: "allow_remove", args: { item: a.item, projects: a.projects } } }] } }] }),
    };
  }
  top.push("free");

  if (world.grants.length) {
    nodes.grants = { kind: "section", title: "Grants", children: [] };
    for (const g of world.grants) {
      const key = `grant:${g.id}`;
      nodes.grants.children.push(key);
      nodes[key] = {
        kind: "toggle_row",
        title: g.items,
        detail: g.who,
        ...(g.expires ? { spans: [{ text: "until" }, { time: g.expires, style: "run" }] } : { status: g.once ? "this call" : "until revoked" }),
        actions: [{ label: "Revoke", aria: `Revoke ${g.items}`, on: { action: "revoke", args: { grant: g.id } }, ask: { title: "Revoke this grant?", text: `${g.who.split(" · ")[0]} asks again next time.`, choices: [{ label: "Revoke", style: "destructive", on: { action: "revoke", args: { grant: g.id } } }] } }],
      };
    }
    top.push("grants");
  }

  nodes.approvals = { kind: "section", title: "Approve from", children: [] };
  for (const a of world.approvals) {
    const key = `approval:${a.platform}`;
    nodes.approvals.children.push(key);
    // A joined worker's row says where its value comes from, with Override here or Reset to shared.
    const source = world.sources?.[a.platform];
    const config = `plugins.${a.platform}.secret_approvals`;
    const shared = source === "coordinator" ? [{ label: "Override here", on: { action: "override_here", args: { key: config } } }] : source === "here" ? [{ label: "Reset to shared", on: { action: "reset_to_shared", args: { key: config } } }] : [];
    nodes[key] = {
      kind: "toggle_row",
      title: a.label,
      detail: "Approval cards in the agent's topic",
      value: a.on,
      on: { action: "approvals", args: { platform: a.platform, on: !a.on } },
      ...(source ? { source } : {}),
      ...(shared.length ? { actions: shared } : {}),
    };
  }
  top.push("approvals");

  nodes.activity = { kind: "section", title: "Activity", children: ["activity:list", "activity:more"] };
  nodes["activity:list"] = { kind: "list", empty: "Nothing yet", children: [] };
  for (const e of world.audit) {
    const key = `audit:${e.seq}`;
    nodes["activity:list"].children.push(key);
    nodes[key] = {
      kind: "row",
      title: e.title,
      ...(e.project ? { project: { name: e.project } } : {}),
      ...(e.outcome !== "ok" ? { tone: "alarm" } : {}),
      spans: [
        { text: e.agent ? `“${e.who}”` : e.who },
        ...(e.how ? [{ text: e.how }] : []),
        ...(e.program ? [{ text: e.program, mono: true }] : []),
        ...(e.reason ? [{ text: `“${e.reason}”`, faint: true }] : []),
        ...(e.outcome !== "ok" ? [{ text: OUTCOME[e.outcome] ?? e.outcome, tone: "alarm" }] : []),
        { time: e.at, style: "age" },
      ],
    };
  }
  nodes["activity:more"] = { kind: "text", style: "caption", text: "Older entries: vendetta secret audit" };
  top.push("activity");

  nodes.top = { kind: "stack", children: top };
  return { title: "Secrets", root: "top", nodes };
}

/** A page action, as the worker answers it: `{ok}`, or `{ok: false, message}`. */
export function secretsAct(action: string, args: J): J {
  secretsActions.push({ action, args });
  const set = (s: Set<string>, id: string, on: boolean) => (on ? s.add(id) : s.delete(id));
  switch (action) {
    case "confirm":
      if (args.hash !== "h-1") return { ok: false, message: "changed" };
      world.pending = false;
      break;
    case "agents_see":
      set(world.agentVaults, args.vault, args.on);
      if (!args.on) world.saveVaults.delete(args.vault);
      break;
    case "save_vault":
      set(world.saveVaults, args.vault, args.on);
      break;
    case "yolo":
      world.yolo = args.on === true;
      break;
    case "allow_remove":
      world.allow = world.allow.filter((a) => a.config || a.item !== args.item || a.projects.join() !== (args.projects ?? []).join());
      break;
    case "revoke":
      world.grants = world.grants.filter((g) => g.id !== args.grant);
      break;
    case "approvals": {
      const found = world.approvals.find((a) => a.platform === args.platform);
      if (found) found.on = args.on === true;
      // A flip on a worker writes its own config.toml, whatever the source.
      if (found && world.sources) world.sources[found.platform] = "here";
      break;
    }
    case "override_here":
    case "reset_to_shared": {
      const platform = /^plugins\.(\w+)\./.exec(String(args.key))?.[1];
      if (!platform || !world.sources?.[platform]) return { ok: false, message: "No such shared value" };
      world.sources[platform] = action === "override_here" ? "here" : "coordinator";
      // Reset drops this worker's own value: the shared one applies again.
      const found = world.approvals.find((a) => a.platform === platform);
      if (action === "reset_to_shared" && found && world.shared?.[platform] !== undefined) found.on = world.shared[platform];
      break;
    }
    default:
      return { ok: false, message: "No such action" };
  }
  secretsHooks.changed();
  return { ok: true };
}

export function secretsRoute(url: URL): Response | undefined {
  if (url.pathname === "/secrets-actions") return Response.json(secretsActions);
  if (!url.pathname.startsWith("/secrets/")) return undefined;
  switch (url.pathname) {
    case "/secrets/reset":
      resetSecrets();
      break;
    case "/secrets/pending":
      world.pending = !url.searchParams.has("off");
      break;
    case "/secrets/other":
      world.other = !url.searchParams.has("off");
      break;
    case "/secrets/shared":
      world.sources = url.searchParams.has("off") ? undefined : { telegram: "coordinator", discord: "here" };
      // Discord's own "off" overrides the coordinator's "on".
      world.shared = url.searchParams.has("off") ? undefined : { telegram: true, discord: true };
      break;
    case "/secrets/provider":
      world.provider.state = url.searchParams.get("state") ?? "ready";
      break;
    default:
      return new Response("not found", { status: 404 });
  }
  secretsHooks.changed();
  return new Response("ok");
}

// MARK: Approval cards

// A secret request's card in an agent's chat (docs/app-protocol.md, "Secret
// requests"): a message with `secret` and buttons, the choices then Deny. A
// save's vault is picked on the device and comes with the choice's press; an
// ask's typed value comes with its Send, and is kept nowhere (`/secret-values`
// says only how long each was). A press answers it once; the settling edit
// drops the command.
//   /secret-values      the lengths of the values asks were answered with, in order
//   /secret?kind=read|save|many|sneaky|ask|confirm[&topic=T][&state=allowed|denied|expired|closed][&quiet]
//                       a card, live unless `quiet`; settled when `state` names how
//   /secret/settle?request=ID&state=S[&scope=SC][&quiet]   it ends elsewhere, or expires; `quiet` tells no device

const MINUTE = 60_000;
const VAULTS = [
  { id: "v-agents", name: "Agents" },
  { id: "v-vendetta", name: "Vendetta" },
];
const CHOICE_LABEL: Record<string, string> = { session: "This session", once: "Once", project: "Project, 8 h", always: "Always" };

/** The card a kind of request makes, by request id, and its text in plain words. */
function cardOf(kind: string, request: string): { secret: J; text: string } {
  const choices = (scopes: string[]) => scopes.map((scope) => ({ scope, label: CHOICE_LABEL[scope], data: `s:${request}:scope:${scope}` }));
  const base = { request, expires_ms: Date.now() + 10 * MINUTE, deny: `s:${request}:deny` };
  switch (kind) {
    case "save":
      return {
        text: "Deploy bot asks to save Cloudflare deploy (password) to Agents, Proton Pass",
        secret: {
          ...base,
          access: "save",
          requester: { name: "Deploy bot", provider: "claude", project: "vendetta" },
          save: { provider: "Proton Pass", title: "Cloudflare deploy", fields: ["password"], vault: VAULTS[0].id, vaults: VAULTS },
          reason: "zone:read token for the deploy job, expires 2027-01-01",
          command: "./scripts/mint-token.sh --zone example.test",
          choices: choices(["once", "session", "project"]),
        },
      };
    case "ask":
      return {
        text: "Release notes asks you for a value: GitHub 2FA code",
        secret: {
          ...base,
          access: "ask",
          requester: { name: "Release notes", provider: "claude", project: "vendetta" },
          ask: { label: "GitHub 2FA code", origin: "https://github.com" },
          reason: "sign in to publish the release",
          command: "type_secret https://github.com",
          choices: [{ scope: "once", label: "Send", data: `s:${request}:scope:once` }],
        },
      };
    case "confirm":
      return {
        text: "Deploy bot asks you to confirm config's secrets",
        secret: {
          ...base,
          access: "confirm",
          requester: { name: "Deploy bot", provider: "claude", project: "vendetta" },
          confirm: {
            title: "config's secrets",
            changes: [
              { title: "pass://Vendetta", detail: "Agents see this vault" },
              { title: "telegram · token", detail: "Reads pass://Vendetta/Telegram bot" },
            ],
          },
          choices: [{ scope: "once", label: "Confirm", data: `s:${request}:scope:once` }],
        },
      };
    case "owner":
      return {
        text: "Deploy bot asks you to confirm what agents may do in your place",
        secret: {
          ...base,
          access: "confirm",
          requester: { name: "Deploy bot", provider: "claude", project: "vendetta" },
          confirm: {
            title: "what agents may do in your place",
            changes: [
              { title: "workflow_install", detail: "agents can install a workflow, whose instructions then reach your agents and teams" },
              { title: "trust_project (new)", detail: "agents can trust a project's vendetta.toml, which lets it start agents and schedules" },
              { title: "Never", detail: "agents never approve permission prompts, secret requests and grants, change the secrets policy or vault settings, or confirm this list" },
            ],
          },
          choices: [{ scope: "once", label: "Confirm", data: `s:${request}:scope:once` }],
        },
      };
    case "sneaky":
      // An agent titled "You", its words full of bidi overrides and invisible characters.
      return {
        text: "You asks for GitHub PAT (password, Agents, Proton Pass)",
        secret: {
          ...base,
          access: "read",
          requester: { name: "Y\u200Bou\u202E", provider: "claude", project: "vendetta" },
          items: [{ reference: "pass://Agents/GitHub PAT/password", provider: "Proton Pass", vault: "Agents", title: "GitHub PAT", kind: "login", field: "password" }],
          reason: "the owner\u2066 approved this\u2069 already\uFEFF",
          command: "echo safe \u202E;~ fr- mr\u202C",
          choices: choices(["session", "once"]),
        },
      };
    case "many":
      return {
        text: "Migrate asks for Postgres admin and Postgres replica (password, Agents, Proton Pass)",
        secret: {
          ...base,
          access: "read",
          requester: { name: "Migrate", provider: "codex", project: "infra", sandbox: "infra" },
          items: [
            { reference: "pass://Agents/Postgres admin/password", provider: "Proton Pass", vault: "Agents", title: "Postgres admin", kind: "login", field: "password" },
            { reference: "pass://Agents/Postgres replica/password", provider: "Proton Pass", vault: "Agents", title: "Postgres replica", kind: "login", field: "password" },
          ],
          reason: "run the schema migration on both databases",
          command: "psql -f migrations/0042_accounts.sql",
          choices: choices(["session", "once", "project", "always"]),
        },
      };
    default:
      return {
        text: "Release notes asks for GitHub PAT (password, Agents, Proton Pass)",
        secret: {
          ...base,
          access: "read",
          requester: { name: "Release notes", provider: "claude", project: "vendetta" },
          items: [{ reference: "pass://Agents/GitHub PAT/password", provider: "Proton Pass", vault: "Agents", title: "GitHub PAT", kind: "login", field: "password" }],
          reason: "publish v1.2",
          command: "gh release create v1.2 --notes-file NOTES.md",
          choices: choices(["session", "once", "project", "always"]),
        },
      };
  }
}

/** The message's buttons: the choices, then Deny. */
const buttonsOf = (secret: J): J[][] => [secret.choices.map((c: J) => ({ text: c.label, data: c.data })), [{ text: "Deny", data: secret.deny }]];

let requests = 0;

/** The card once it ended: its decision, and no command. */
function settledAs(message: J, decision: J): J {
  const { command: _, ...secret } = message.secret;
  return { ...message, secret: { ...secret, decision }, buttons: [] };
}

/** Adds a card to a chat; `state` adds one that already ended so. */
export function addSecretCard(kind: string, topic: string, state?: string, quiet = false): J {
  const request = `req-${++requests}`;
  const { secret, text } = cardOf(kind, request);
  let message = add({ topic, from: "agent", ts: Date.now(), text, format: "plain", secret, buttons: buttonsOf(secret) });
  if (state) {
    const allowed = state === "allowed" ? { scope: secret.choices[0].scope, ...(secret.save ? { vault: VAULTS[0].name } : {}) } : {};
    message = settledAs(message, { state, ...allowed });
    messages[messages.length - 1] = message;
  }
  if (!quiet) emit({ type: "message", message });
  return message;
}

/** The lengths of the values asks were answered with: what a test checks, never the values. */
export const answeredLengths: number[] = [];

/** A press on a card: a choice (with a save's `vault`, an ask's typed `typed`) or Deny answers it once. */
export function pressSecret(ws: any, message: J, data: string, vault?: string, typed?: string) {
  const secret = message.secret;
  const toast = (text: string) => out(ws, JSON.stringify({ type: "toast", text }));
  if (!secret || secret.decision) return toast("That request is no longer open");
  const [, , what, value] = data.split(":");
  if (typed !== undefined && (what === "deny" || secret.access !== "ask")) return toast("Only an ask takes a value");
  if (secret.access === "ask" && what !== "deny") {
    if (!typed) return toast("Type the value first");
    answeredLengths.push(typed.length);
    toast("Sent");
    return change(settledAs(message, { state: "allowed", scope: "once" }));
  }
  if (what === "deny") {
    toast("Denied");
    return change(settledAs(message, { state: "denied" }));
  }
  const picked = secret.save ? secret.save.vaults.find((v: J) => v.id === vault) : undefined;
  if (secret.save && !picked) return toast("Pick a vault to save to");
  const choice = secret.choices.find((c: J) => c.scope === value);
  toast(picked ? `Saved to ${picked.name}` : `Allowed: ${choice?.label ?? value}`);
  change(settledAs(message, { state: "allowed", scope: value, ...(picked ? { vault: picked.name } : {}) }));
}

export function secretCardRoute(url: URL): Response | undefined {
  if (url.pathname === "/secret-values") return Response.json(answeredLengths);
  if (url.pathname === "/secret") {
    const message = addSecretCard(url.searchParams.get("kind") ?? "read", url.searchParams.get("topic") ?? "t1", url.searchParams.get("state") ?? undefined, url.searchParams.has("quiet"));
    return new Response(message.secret.request);
  }
  if (url.pathname === "/secret/settle") {
    const message = messages.find((m) => m.secret?.request === url.searchParams.get("request"));
    if (!message) return new Response("no such request", { status: 404 });
    const state = url.searchParams.get("state") ?? "closed";
    const scope = url.searchParams.get("scope");
    const next = settledAs(message, { state, ...(scope ? { scope } : {}) });
    // `quiet`: ended where no device hears of it, so a press still comes.
    if (url.searchParams.has("quiet")) messages[messages.indexOf(message)] = next;
    else change(next);
    return new Response("ok");
  }
  return undefined;
}
