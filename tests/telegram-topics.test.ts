import { afterEach, expect, test } from "bun:test";
import { mkdtempSync, readFileSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { TopicRouter } from "../integrations/telegram-topics";
import type { Agent, MessageBatch } from "../integrations/telegram-mcp";

type Call = { name: string; args: Record<string, unknown> };
const directories: string[] = [];
afterEach(() => { for (const path of directories.splice(0)) rmSync(path, { recursive: true, force: true }); });

function worker(changes: Partial<Agent> = {}): Agent {
  return { id: "opaque-live-1", conversation_key: "socket:omp:session-1", process_key: "boot:100:1", provider: "omp",
    session_id: "session-1", title: "Fix routing", state: "idle", pid: 100, project: "muxscope", cwd: "/workspace",
    pane: "%2", updated_ms: 1, ...changes };
}

class Fixture {
  readonly directory = mkdtempSync(join(tmpdir(), "muxscope-topics-"));
  readonly path = join(this.directory, "state.json");
  readonly mcpCalls: Call[] = [];
  readonly telegramCalls: Call[] = [];
  readonly notifications: string[] = [];
  agents: Agent[] = [worker()];
  replies = new Map<string, Array<{ id: string; text: string }>>();
  supported = true;
  failDiscovery = false;
  onMcp?: (call: Call) => unknown | Promise<unknown>;
  onTelegram?: (call: Call) => unknown | Promise<unknown>;
  router: TopicRouter;
  nextThread = 10;

  constructor() {
    directories.push(this.directory);
    this.router = this.create();
  }

  create(): TopicRouter {
    return new TopicRouter({ statePath: this.path, ownerId: 7, botId: 9, masterPid: 999,
      notify: message => { this.notifications.push(message); },
      renderReply: markdown => {
        const parts: Array<{ text: string; parseMode: "HTML" }> = [];
        let part = "";
        for (const character of markdown) {
          if (part.length + character.length > 4000) { parts.push({ text: part, parseMode: "HTML" }); part = ""; }
          part += character;
        }
        if (part) parts.push({ text: part, parseMode: "HTML" });
        return parts;
      },
      mcp: { call: async <T>(name: string, args: Record<string, unknown> = {}): Promise<T> => {
        const call = { name, args };
        this.mcpCalls.push(call);
        const replacement = await this.onMcp?.(call);
        if (replacement !== undefined) return replacement as T;
        if (name === "list_agents") {
          if (this.failDiscovery) throw new Error("discovery unavailable");
          return { agents: this.agents.map(agent => ({ ...agent })) } as T;
        }
        if (name === "read_agent_messages") {
          const messages = this.replies.get(String(args.id)) ?? [];
          return { supported: this.supported, untrusted: true, cursor: String(messages.length),
            messages: args.cursor === undefined ? [] : messages.slice(Number(args.cursor)) } as T;
        }
        if (name === "read_agent") return { id: args.id, text: "current terminal content", untrusted: true } as T;
        if (name === "send_message") return { id: args.id, submitted: true, completed: false } as T;
        if (name === "interrupt_agent") return { id: args.id, interrupt_sent: true } as T;
        throw new Error(`Unexpected MCP method ${name}`);
      } },
      telegram: { call: async <T>(name: string, args: Record<string, unknown> = {}): Promise<T> => {
        const call = { name, args };
        this.telegramCalls.push(call);
        const replacement = await this.onTelegram?.(call);
        if (replacement !== undefined) return replacement as T;
        if (name === "createForumTopic") return { message_thread_id: this.nextThread++ } as T;
        if (name === "sendMessage") return { message_id: this.telegramCalls.length } as T;
        return true as T;
      } },
    });
  }

  restart(): void { this.router.stop(); this.router = this.create(); }

  update(id: number, value: string, changes: Record<string, unknown> = {}): unknown {
    return { update_id: id, message: { message_id: id, message_thread_id: 10,
      chat: { id: 7, type: "private" }, from: { id: 7, is_bot: false }, text: value, ...changes } };
  }

  calls(name: string): Call[] {
    return [...this.mcpCalls, ...this.telegramCalls].filter(call => call.name === name);
  }

  sent(): string[] {
    return this.telegramCalls.filter(call => call.name === "sendMessage").map(call => String(call.args.text));
  }
}

test("discovery creates bounded worker topics, excludes Master, renames, and suppresses backlog", async () => {
  const f = new Fixture();
  f.agents[0].title = "x".repeat(115) + "\u{1F680}".repeat(20);
  f.agents.push(worker({ id: "opaque-master", pid: 999, conversation_key: "master" }));
  f.replies.set("opaque-live-1", [{ id: "old", text: "SECRET OLD BACKLOG" }]);
  await f.router.reconcile();
  expect(f.calls("createForumTopic")).toHaveLength(1);
  const name = String(f.calls("createForumTopic")[0].args.name);
  expect(name.length).toBeLessThanOrEqual(128);
  expect(/[\uD800-\uDBFF]$/.test(name)).toBe(false);
  expect(f.sent().join("\n")).not.toContain("SECRET OLD BACKLOG");
  f.agents[0].title = "New title";
  f.replies.get("opaque-live-1")!.push({ id: "new", text: "new completed reply" });
  await f.router.reconcile();
  expect(f.calls("editForumTopic")[0].args.name).toBe("muxscope / New title");
  expect(f.sent().filter(value => value === "new completed reply")).toHaveLength(1);
  await f.router.reconcile();
  expect(f.sent().filter(value => value === "new completed reply")).toHaveLength(1);
  const metadata = readFileSync(f.path, "utf8");
  expect(metadata).not.toContain("SECRET OLD BACKLOG");
  expect(metadata).not.toContain("new completed reply");
  expect(metadata).not.toContain("opaque-live-1");
  expect(statSync(f.path).mode & 0o777).toBe(0o600);
});

test("successful absence drains the exited handle before closing and resumes the same topic", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.replies.set("opaque-live-1", [{ id: "final", text: "final reply after exit" }]);
  f.agents = [];
  await f.router.reconcile();
  const output = f.telegramCalls.findIndex(call => call.args.text === "final reply after exit");
  const closed = f.telegramCalls.findIndex(call => call.name === "closeForumTopic");
  expect(output).toBeGreaterThan(-1);
  expect(closed).toBeGreaterThan(output);
  f.restart();
  f.agents = [worker({ id: "opaque-resumed", process_key: "boot:101:2", pid: 101 })];
  f.replies.set("opaque-resumed", [{ id: "final", text: "final reply after exit" }, { id: "next", text: "new resumed reply" }]);
  await f.router.reconcile();
  expect(f.calls("createForumTopic")).toHaveLength(1);
  expect(f.calls("reopenForumTopic")[0].args.message_thread_id).toBe(10);
  expect(f.sent().filter(value => value === "final reply after exit")).toHaveLength(1);
  expect(f.sent()).toContain("new resumed reply");
  await f.router.handleUpdate(f.update(1, "new question"));
  expect(f.calls("send_message")[0].args.id).toBe("opaque-resumed");
});

test("a provisional process upgrades its key without creating another topic", async () => {
  const f = new Fixture();
  f.agents = [worker({ conversation_key: "process:100", session_id: "" })];
  f.onMcp = ({ name, args }) => {
    if (name === "read_agent_messages" && args.id === "opaque-live-1") throw new Error("Transcript requires an exact session ID");
  };
  await f.router.reconcile();
  f.agents = [worker({ id: "opaque-with-session" })];
  f.supported = true;
  f.replies.set("opaque-with-session", [{ id: "history", text: "do not replay migration history" }]);
  await f.router.reconcile();
  expect(f.calls("createForumTopic")).toHaveLength(1);
  expect(f.calls("closeForumTopic")).toHaveLength(0);
  expect(f.sent()).not.toContain("do not replay migration history");
  await f.router.handleUpdate(f.update(2, "after migration"));
  expect(f.calls("send_message")[0].args.id).toBe("opaque-with-session");
});

test("session discovery closes a provisional topic and reopens its existing archive", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.agents = [];
  await f.router.reconcile();
  f.agents = [worker({ id: "opaque-provisional", conversation_key: "process:102", process_key: "boot:102:3", pid: 102, session_id: "" })];
  f.supported = false;
  await f.router.reconcile();
  f.agents = [worker({ id: "opaque-resume", process_key: "boot:102:3", pid: 102 })];
  await f.router.reconcile();
  expect(f.calls("createForumTopic")).toHaveLength(2);
  expect(f.calls("closeForumTopic").map(call => call.args.message_thread_id)).toEqual([10, 11]);
  expect(f.calls("reopenForumTopic").map(call => call.args.message_thread_id)).toEqual([10]);
  await f.router.handleUpdate(f.update(3, "do not route retired topic", { message_thread_id: 11 }));
  expect(f.calls("send_message")).toHaveLength(0);
});

test("duplicate live conversation identities block creation, lifecycle, and input", async () => {
  const f = new Fixture();
  f.agents.push(worker({ id: "opaque-duplicate", process_key: "boot:101:2", pid: 101 }));
  await f.router.reconcile();
  expect(f.calls("createForumTopic")).toHaveLength(0);
  f.agents.pop();
  await f.router.reconcile();
  f.agents.push(worker({ id: "opaque-duplicate", process_key: "boot:101:2", pid: 101 }));
  await f.router.reconcile();
  expect(await f.router.handleUpdate(f.update(4, "ambiguous input"))).toBe(true);
  expect(f.calls("send_message")).toHaveLength(0);
  expect(f.calls("closeForumTopic")).toHaveLength(0);
});

test("owned topics consume unauthorized, edited, media, and service updates without provider input", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  let id = 10;
  for (const changes of [
    { from: { id: 8, is_bot: false } }, { from: { id: 7, is_bot: true } },
    { chat: { id: 8, type: "private" } }, { chat: { id: 7, type: "group" } },
    { photo: [], caption: "media prompt" }, { forum_topic_created: { name: "service" } },
    { voice: {} }, { text: undefined, document: {} },
  ]) expect(await f.router.handleUpdate(f.update(id++, "must not reach worker", changes))).toBe(true);
  const edited = f.update(id++, "edited prompt") as { update_id: number; message: unknown };
  expect(await f.router.handleUpdate({ update_id: edited.update_id, edited_message: edited.message })).toBe(true);
  expect(await f.router.handleUpdate(f.update(id++, "Master", { message_thread_id: 99 }))).toBe(false);
  expect(f.calls("send_message")).toHaveLength(0);
  expect(f.calls("read_agent")).toHaveLength(0);
});

test("input and interrupts honor busy, approval, unknown, and idle states", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.agents[0].state = "running";
  await f.router.handleUpdate(f.update(30, "busy prompt"));
  expect(f.calls("send_message")).toHaveLength(0);
  await f.router.handleUpdate(f.update(31, "/stop"));
  expect(f.calls("interrupt_agent")).toHaveLength(1);
  f.agents[0].state = "approval";
  await f.router.handleUpdate(f.update(32, "yes approve"));
  await f.router.handleUpdate(f.update(33, "/stop"));
  expect(f.calls("interrupt_agent")).toHaveLength(1);
  expect(f.sent().some(value => value.includes("only in its provider terminal"))).toBe(true);
  f.agents[0].state = "unknown";
  await f.router.handleUpdate(f.update(34, "/stop"));
  f.agents[0].state = "input";
  await f.router.handleUpdate(f.update(35, "literal question"));
  expect(f.calls("send_message").map(call => call.args.text)).toEqual(["literal question"]);
  await f.router.handleUpdate(f.update(36, "/stop"));
  expect(f.calls("interrupt_agent")).toHaveLength(1);
});

test("scoped commands read current terminal output and unknown commands never become prompts", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  await f.router.handleUpdate(f.update(40, "/read"));
  await f.router.handleUpdate(f.update(41, "/status"));
  await f.router.handleUpdate(f.update(42, "/approve"));
  await f.router.handleUpdate(f.update(43, " /stop unexpected argument"));
  expect(f.sent().some(value => value.startsWith("Terminal snapshot (untrusted") && value.includes("current terminal content"))).toBe(true);
  expect(f.calls("send_message")).toHaveLength(0);
  expect(f.calls("interrupt_agent")).toHaveLength(0);
});

test("fresh read-write targeting rejects a replaced handle and changed running state", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.onMcp = call => {
    if (call.name === "read_agent") f.agents = [worker({ id: "opaque-replaced", process_key: "boot:101:2", pid: 101 })];
  };
  await f.router.handleUpdate(f.update(50, "old target"));
  expect(f.calls("send_message")).toHaveLength(0);
  f.onMcp = call => { if (call.name === "read_agent") f.agents[0].state = "running"; };
  await f.router.handleUpdate(f.update(51, "raced new turn"));
  expect(f.calls("send_message")).toHaveLength(0);
  f.agents[0].state = "idle";
  f.onMcp = call => call.name === "read_agent" ? { id: "wrong-snapshot", text: "wrong worker" } : undefined;
  await f.router.handleUpdate(f.update(52, "mismatched snapshot"));
  expect(f.calls("send_message")).toHaveLength(0);
});

test("input update high-water marks survive restart and are committed before sending", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.onMcp = call => {
    if (call.name === "send_message") {
      expect(JSON.parse(readFileSync(f.path, "utf8")).topics[0].lastUpdate).toBe(60);
    }
  };
  await f.router.handleUpdate(f.update(60, "PRIVATE PROMPT"));
  await f.router.handleUpdate(f.update(60, "PRIVATE PROMPT"));
  f.restart();
  await f.router.handleUpdate(f.update(59, "older duplicate"));
  await f.router.handleUpdate(f.update(60, "PRIVATE PROMPT"));
  expect(f.calls("send_message")).toHaveLength(1);
  expect(readFileSync(f.path, "utf8")).not.toContain("PRIVATE PROMPT");
});

test("failed discovery and router shutdown never archive topics", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.failDiscovery = true;
  await expect(f.router.reconcile()).rejects.toThrow();
  expect(await f.router.handleUpdate(f.update(70, "unavailable target"))).toBe(true);
  f.router.stop();
  await expect(f.router.reconcile()).rejects.toThrow();
  expect(await f.router.handleUpdate(f.update(71, "stopped"))).toBe(true);
  expect(f.calls("closeForumTopic")).toHaveLength(0);
  expect(f.calls("send_message")).toHaveLength(0);
});

test("unsupported providers emit labelled snapshots only on later idle/input transitions", async () => {
  const f = new Fixture();
  f.supported = false;
  await f.router.reconcile();
  expect(f.calls("read_agent")).toHaveLength(0);
  f.agents[0].state = "running";
  await f.router.reconcile();
  expect(f.calls("read_agent")).toHaveLength(0);
  f.agents[0].state = "input";
  await f.router.reconcile();
  await f.router.reconcile();
  expect(f.calls("read_agent")).toHaveLength(1);
  expect(f.sent().filter(value => value.includes("structured replies unsupported"))).toHaveLength(1);
});

test("chunk progress survives stop/restart without persisting or replaying successful text", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  const reply = "a".repeat(3999) + "\u{1F680}" + "b".repeat(4001);
  f.replies.set("opaque-live-1", [{ id: "long-final", text: reply }]);
  f.onTelegram = call => {
    if (call.name === "sendMessage" && call.args.text === "a".repeat(3999)) f.router.stop();
  };
  await f.router.reconcile();
  expect(readFileSync(f.path, "utf8")).not.toContain("aaaa");
  f.onTelegram = undefined;
  f.restart();
  await f.router.reconcile();
  const pieces = f.sent().filter(value => value.startsWith("a") || value.startsWith("b") || value.startsWith("\u{1F680}"));
  expect(pieces.join("")).toBe(reply);
  expect(pieces.every(value => value.length <= 4000)).toBe(true);
  for (const call of f.calls("sendMessage")) {
    expect(call.args.parse_mode).toBe(pieces.includes(String(call.args.text)) ? "HTML" : undefined);
    expect(call.args.link_preview_options).toEqual({ is_disabled: true });
  }
});

test("ambiguous partial delivery is persisted and never blindly replayed", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.replies.set("opaque-live-1", [{ id: "partial", text: "a".repeat(4000) + "b".repeat(20) }]);
  f.onTelegram = call => {
    if (call.name === "sendMessage" && String(call.args.text).startsWith("b")) throw new Error("response lost after possible send");
  };
  await f.router.reconcile();
  f.onTelegram = undefined;
  await f.router.reconcile();
  f.restart();
  await f.router.reconcile();
  expect(f.sent().filter(value => value.startsWith("a") || value.startsWith("b"))).toEqual(["a".repeat(4000), "b".repeat(20)]);
  expect(f.notifications.some(value => value.includes("uncertain"))).toBe(true);
});

test("ambiguous topic creation and provider sends are never retried across restart", async () => {
  const create = new Fixture();
  create.onTelegram = call => { if (call.name === "createForumTopic") throw new Error("topic created but response lost"); };
  await create.router.reconcile();
  create.onTelegram = undefined;
  create.restart();
  await create.router.reconcile();
  expect(create.calls("createForumTopic")).toHaveLength(1);
  const input = new Fixture();
  await input.router.reconcile();
  input.onMcp = call => { if (call.name === "send_message") throw new Error("provider receipt lost"); };
  expect(await input.router.handleUpdate(input.update(80, "uncertain prompt"))).toBe(true);
  input.onMcp = undefined;
  input.restart();
  await input.router.handleUpdate(input.update(80, "uncertain prompt"));
  await input.router.handleUpdate(input.update(81, "not an automatic retry"));
  expect(input.calls("send_message")).toHaveLength(1);
});

test("corrupt or wrong-scope metadata is preserved and cannot duplicate topics", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.router.stop();
  for (const broken of ["{broken", JSON.stringify({ version: 1, ownerId: 8, botId: 9, topics: [] })]) {
    writeFileSync(f.path, broken);
    f.router = f.create();
    await expect(f.router.reconcile()).rejects.toThrow();
    expect(await f.router.handleUpdate(f.update(90, "must not become Master input"))).toBe(true);
    expect(readFileSync(f.path, "utf8")).toBe(broken);
  }
  expect(f.calls("createForumTopic")).toHaveLength(1);
});

test("lifecycle and inbound operations serialize and stopped reads cannot start sends", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  const gate = Promise.withResolvers<void>();
  const entered = Promise.withResolvers<void>();
  f.onMcp = async call => {
    if (call.name === "read_agent") { entered.resolve(); await gate.promise; }
  };
  const inbound = f.router.handleUpdate(f.update(100, "queued input"));
  await entered.promise;
  const before = f.calls("list_agents").length;
  const lifecycle = f.router.reconcile();
  expect(f.calls("list_agents")).toHaveLength(before);
  f.router.stop();
  gate.resolve();
  expect(await inbound).toBe(true);
  await expect(lifecycle).rejects.toThrow();
  expect(f.calls("send_message")).toHaveLength(0);
});

test("message pagination preserves ordering and baseline ignores even unsolicited historical text", async () => {
  const f = new Fixture();
  f.onMcp = call => {
    if (call.name !== "read_agent_messages") return;
    if (call.args.cursor === undefined) return { cursor: "base", supported: true, untrusted: true,
      messages: [{ id: "history", text: "unsolicited history" }] } satisfies MessageBatch;
    if (call.args.cursor === "base") return { cursor: "part", supported: true, untrusted: true, has_more: true,
      messages: [{ id: "first", text: "first page" }] } satisfies MessageBatch;
    if (call.args.cursor === "part") return { cursor: "end", supported: true, untrusted: true,
      messages: [{ id: "second", text: "second page" }] } satisfies MessageBatch;
    return { cursor: "end", supported: true, untrusted: true, messages: [] } satisfies MessageBatch;
  };
  await f.router.reconcile();
  expect(f.sent()).not.toContain("unsolicited history");
  await f.router.reconcile();
  expect(f.sent().filter(value => value.endsWith("page"))).toEqual(["first page", "second page"]);
});

test("missing transcripts preserve the baseline and prevent premature final archiving", async () => {
  const f = new Fixture();
  f.onMcp = call => { if (call.name === "read_agent_messages") throw new Error("temporary missing transcript"); };
  await f.router.reconcile();
  expect(f.calls("createForumTopic")).toHaveLength(1);
  expect(f.sent().some(value => value.includes("idle"))).toBe(true);
  f.replies.set("opaque-live-1", [{ id: "history", text: "history written before baseline" }]);
  f.onMcp = undefined;
  await f.router.reconcile();
  expect(f.sent()).not.toContain("history written before baseline");
  f.replies.get("opaque-live-1")!.push({ id: "final", text: "final pending text" });
  f.agents = [];
  f.onMcp = call => { if (call.name === "read_agent_messages") throw new Error("temporary read failure"); };
  await f.router.reconcile();
  expect(f.calls("closeForumTopic")).toHaveLength(0);
  f.onMcp = undefined;
  await f.router.reconcile();
  expect(f.sent()).toContain("final pending text");
  expect(f.calls("closeForumTopic")).toHaveLength(1);
});

test("a failed idempotent close does not resend the successful archive notice", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.agents = [];
  f.onTelegram = call => { if (call.name === "closeForumTopic") throw new Error("close response lost"); };
  await f.router.reconcile();
  f.onTelegram = undefined;
  await f.router.reconcile();
  expect(f.calls("closeForumTopic")).toHaveLength(2);
  expect(f.sent().filter(value => value.includes("topic is archived"))).toHaveLength(1);
});

test("a partially delivered plain reply is not repartitioned after the rendering upgrade", async () => {
  const f = new Fixture();
  await f.router.reconcile();
  f.replies.set("opaque-live-1", [{ id: "partial", text: "a".repeat(8000) }]);
  f.onTelegram = call => { if (call.name === "sendMessage" && call.args.text === "a".repeat(4000)) f.router.stop(); };
  await f.router.reconcile();
  const saved = JSON.parse(readFileSync(f.path, "utf8"));
  delete saved.topics[0].progress[0].rendering;
  writeFileSync(f.path, JSON.stringify(saved));
  const sent = f.sent();
  f.onTelegram = undefined;
  f.restart();
  await f.router.reconcile();
  expect(f.sent()).toEqual(sent);
});
