// What Vendetta gives OpenCode 2 in its background service, which runs the conversations of
// every terminal: the owner's workflows and the central tools. The service cannot tell which
// terminal shows a session, so a terminal's state and input are `vendetta/tui.ts`'s.
// API: `@opencode/plugin` 2.6 (opencode.ai/docs/build/plugins).
import { execFile } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { homedir } from "node:os";
import { join } from "node:path";
import { createReporter } from "./.vendetta/reporter.ts";

type Hook = (event: any) => Promise<void> | void;
type Editor = { get(id: string): unknown; add?(skill: unknown): void; set?(name: string, config: unknown): void };
/** The part of OpenCode 2's plugin context this uses. */
type ServerContext = {
  session: {
    get(input: { sessionID: string }): Promise<{ parentID?: string }>;
    hook(name: "context" | "prompt", run: Hook): unknown;
  };
  skill: { transform(edit: (editor: Editor) => void): unknown; reload(): Promise<void> };
  mcp: { transform(edit: (editor: Editor) => void): unknown; reload(): Promise<void> };
};

const record = (value: unknown): value is Record<string, unknown> => value !== null && typeof value === "object";
const identifier = (value: unknown): value is string => typeof value === "string" && value.length > 0;

/** The owner's workflows for an agent's role and project, as the worker composes
 * them (`vendetta workflow mine`), which takes the agent from the processes above
 * the call and from `env`: read at most every `every` ms, each read bounded by 3 s;
 * the last text stands while a read fails. */
function workflowReader(env: Record<string, string>, every = 30000): () => Promise<string> {
  let text = "";
  let read = -Infinity;
  let pending: Promise<string> | null = null;
  const fetch = () => new Promise<string>((resolve) => {
    execFile("vendetta", ["workflow", "mine", "--json"],
      { timeout: 3000, maxBuffer: 1 << 20, env: { ...process.env, ...env } }, (error, stdout) => {
        try {
          const answer = error ? undefined : JSON.parse(String(stdout));
          if (typeof answer?.text === "string") text = answer.text;
        } catch { /* the last text stands */ }
        // None applying is read again next turn, as a new manager's is.
        read = text ? Date.now() : -Infinity;
        resolve(text);
      });
  });
  return () => {
    if (Date.now() - read < every) return Promise.resolve(text);
    pending ??= fetch().finally(() => { pending = null; });
    return pending;
  };
}

/** The file that lists the folders Vendetta registered (`tools_register`). */
function toolsFile(): string {
  // A test's own home (`VENDETTA_TEST_HARNESS_HOME`) holds what the harness plugin registered.
  const root = process.env.VENDETTA_TEST_HARNESS_HOME
    ? join(process.env.VENDETTA_TEST_HARNESS_HOME, ".config/opencode")
    : process.env.OPENCODE_CONFIG_DIR
      || join(process.env.XDG_CONFIG_HOME || join(homedir(), ".config"), "opencode");
  return join(root, "plugins/.vendetta/tools.json");
}

/** The folders Vendetta registered; throws when none ever was. */
function toolFolders(): string[] {
  const dirs: unknown = JSON.parse(readFileSync(toolsFile(), "utf8")).dirs;
  return Array.isArray(dirs) ? dirs.filter(dir => typeof dir === "string" && dir.startsWith("/")) : [];
}

/** A registered folder's gateway entry; throws or answers none when it has none. */
function gatewayOf(dir: string): string[] | undefined {
  const entry = JSON.parse(readFileSync(join(dir, ".mcp.json"), "utf8")).mcpServers?.vendetta;
  if (typeof entry?.command !== "string") return undefined;
  return [entry.command, ...(Array.isArray(entry.args) ? entry.args.filter((arg: unknown) => typeof arg === "string") : [])];
}

/** The most sessions whose workflows are kept. */
const SESSIONS = 256;

/** A skill's frontmatter, as OpenCode reads it, and the text below it. */
function parsed(text: string): { data: Record<string, unknown>; content: string } | undefined {
  const match = /^---\r?\n([\s\S]*?)\r?\n---[ \t]*(?:\r?\n|$)/.exec(text);
  if (!match) return { data: {}, content: text };
  const yaml = (globalThis as any).Bun?.YAML;
  let data: unknown;
  try { data = yaml?.parse(match[1]); } catch { /* Read line by line below. */ }
  if (!record(data)) data = Object.fromEntries([...match[1].matchAll(/^([\w-]+):[ \t]*(\S.*)$/gm)]
    .map(([, key, value]) => [key, value.trim().replace(/^(["'])(.*)\1$/, "$2")]));
  return { data: data as Record<string, unknown>, content: text.slice(match[0].length) };
}

/** The skills in the folders Vendetta registered. */
function skills() {
  const found = [];
  for (const dir of toolFolders()) {
    let names: string[] = [];
    try { names = readdirSync(join(dir, "skills")).sort(); } catch { /* None there. */ }
    for (const id of names) {
      const path = join(dir, "skills", id, "SKILL.md");
      try {
        const skill = parsed(readFileSync(path, "utf8"));
        if (!skill) continue;
        const { name, description } = skill.data;
        found.push({ id, name: identifier(name) ? name : id, ...(identifier(description) ? { description } : {}),
          ...([true, "true"].includes(skill.data["disable-model-invocation"] as any) ? { autoinvoke: false } : {}),
          path, content: skill.content });
      } catch { /* No skill, or unreadable: the others still load. */ }
    }
  }
  return found;
}

/** The gateway's command: the first registered folder's that has one. */
function gateway(): string[] | undefined {
  for (const dir of toolFolders()) {
    try {
      const command = gatewayOf(dir);
      if (command) return command;
    } catch { /* A broken gateway entry never breaks OpenCode's other servers. */ }
  }
}

/** `read`'s answer, or `none` while nothing is registered. */
function registered<T>(read: () => T, none: T): T {
  try { return read(); } catch { return none; }
}

async function setup(context: ServerContext) {
  // The central tools: read again before a prompt starts a turn, so a change to the folder
  // needs no restart. One of the owner's with the same name stands.
  let loaded = { skills: "", gateway: "" };
  const now = () => ({
    skills: JSON.stringify(registered(skills, [])),
    gateway: JSON.stringify(registered(gateway, undefined) ?? null),
  });
  await context.skill.transform(editor => {
    for (const skill of registered(skills, [])) if (!editor.get(skill.id)) editor.add!(skill);
  });
  await context.mcp.transform(editor => {
    const command = registered(gateway, undefined);
    if (command && !editor.get("vendetta")) editor.set!("vendetta", { type: "local", command });
  });
  loaded = now();
  await context.session.hook("prompt", async () => {
    try {
      const held = loaded;
      loaded = now();
      // A gateway's handshake may take 30 s: the prompt goes on, and the tools come once they are there.
      let timer: NodeJS.Timeout;
      await Promise.race([
        Promise.allSettled([
          loaded.skills !== held.skills && context.skill.reload(),
          loaded.gateway !== held.gateway && context.mcp.reload(),
        ]),
        new Promise<void>(resolve => { timer = setTimeout(resolve, 1000); }),
      ]);
      clearTimeout(timer!);
    } catch { /* Never hold the owner's prompt. */ }
  });

  // The owner's workflows in a root session's system prompt; a subagent's answers its
  // parent, not the owner. The session names the terminal that shows it.
  const roots = new Map<string, () => Promise<string>>();
  await context.session.hook("context", async (event: unknown) => {
    try {
      if (!record(event) || !identifier(event.sessionID) || !Array.isArray(event.system)) return;
      let workflows = roots.get(event.sessionID);
      if (!workflows) {
        if ((await context.session.get({ sessionID: event.sessionID })).parentID) return;
        workflows = workflowReader({ OPENCODE_SESSION_ID: event.sessionID });
        if (roots.size >= SESSIONS) roots.delete(roots.keys().next().value!);
        roots.set(event.sessionID, workflows);
      }
      const text = await workflows();
      if (text && !event.system.some((part: any) => part?.text === text)) event.system.push({ type: "text", text });
    } catch { /* Never break the provider's prompt. */ }
  });
}

/** What OpenCode 1 runs of this file, in its terminal: only the word that it is too old. */
async function server() {
  const reporter = createReporter();
  const tell = () => {
    if (!reporter.known()) setTimeout(tell, 5000).unref?.();
    else reporter.publish("", { state: "unknown", activity: "started", detail: "Needs OpenCode 2: this is OpenCode 1" });
  };
  tell();
  return {};
}

export default { id: "vendetta", server, setup };
