// Secrets: the approval cards of secrets-cards.spec.ts.
// A secret request's card in an agent's chat (docs/app-protocol.md, "Secret
// requests"): a message with `secret` and buttons, the choices then Deny. A
// save's vault is picked on the device and comes with the choice's press; an
// ask's typed value comes with its Send, and is kept nowhere (`/secret-values`
// says only how long each was). A press answers it once; the settling edit
// drops the command.
//   /secret-values      the lengths of the values asks were answered with, in order
//   /secret?kind=read|save|many|sneaky|ask|confirm|owner|computers|command[&topic=T][&state=allowed|denied|expired|closed][&quiet]
//                       a card, live unless `quiet`; settled when `state` names how; `computers` in the root chat
//   /secret/settle?request=ID&state=S[&scope=SC][&quiet]   it ends elsewhere, or expires; `quiet` tells no device

import { add, messages } from "./world";
import { change, emit, out } from "./engine";

type J = any;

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
    case "command":
      return {
        text: "Deploy bot asks you to confirm running workflow_remove",
        secret: {
          ...base,
          access: "confirm",
          requester: { name: "Deploy bot", provider: "claude", project: "vendetta" },
          confirm: {
            title: "running workflow_remove",
            command: true,
            changes: [
              { title: "Method", detail: "workflow_remove" },
              { title: "name", detail: "\"careful\"" },
            ],
          },
          choices: [{ scope: "once", label: "Allow", data: `s:${request}:scope:once` }],
        },
      };
    case "owner":
      return {
        text: "Deploy bot asks you to confirm what agents may do",
        secret: {
          ...base,
          access: "confirm",
          requester: { name: "Deploy bot", provider: "claude", project: "vendetta" },
          confirm: {
            title: "what agents may do",
            changes: [
              { title: "workflow_install", detail: "agents can install a workflow, whose instructions then reach your agents and teams" },
              { title: "trust_project (new)", detail: "agents can trust a project's vendetta.toml, which lets it start agents and schedules" },
              { title: "Never", detail: "agents never approve permission prompts, secret requests and grants, change the secrets policy or vault settings, or confirm this list" },
            ],
          },
          choices: [{ scope: "once", label: "Confirm", data: `s:${request}:scope:once` }],
        },
      };
    case "computers":
      // What waits in two computers' own settings: no agent asks, and it waits until it is decided.
      return {
        text: "mac and box ask you to confirm what agents may do",
        secret: {
          ...base,
          expires_ms: undefined,
          access: "confirm",
          requester: { name: "", computers: ["mac", "box"] },
          confirm: {
            title: "what agents may do",
            changes: [
              { title: "claude args once confirmed", detail: "\"--one\" \"--two\"" },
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
export function addSecretCard(kind: string, topic: string | undefined, state?: string, quiet = false): J {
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
    const kind = url.searchParams.get("kind") ?? "read";
    const message = addSecretCard(kind, kind === "computers" ? undefined : (url.searchParams.get("topic") ?? "t1"), url.searchParams.get("state") ?? undefined, url.searchParams.has("quiet"));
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
