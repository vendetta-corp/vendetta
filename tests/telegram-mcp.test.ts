import { test, expect } from "bun:test";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { MuxscopeClient, type Agent, type MessageBatch } from "../integrations/telegram-mcp";

function serverScript(body: string): string {
  return String.raw`
const readline = require("node:readline");
const rl = readline.createInterface({ input: process.stdin });
function send(value) { process.stdout.write(JSON.stringify(value) + "\n"); }
${body}
`;
}

function clientFor(script: string, options: Record<string, unknown> = {}): MuxscopeClient {
  return new MuxscopeClient({
    command: process.execPath,
    args: ["-e", script],
    timeoutMs: 1_000,
    ...(options as { timeoutMs?: number; maxFrameBytes?: number; env?: Record<string, string> }),
  });
}

function cleanup(client: MuxscopeClient, directory?: string): Promise<void> {
  return client.close().then(() => {
    if (directory !== undefined) rmSync(directory, { recursive: true, force: true });
  });
}

test("performs MCP initialization and decodes structured and text tool results", async () => {
  const client = clientFor(serverScript(String.raw`
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    if (request.params.protocolVersion !== "2025-11-25") process.exit(11);
    send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
    return;
  }
  if (request.method === "notifications/initialized") return;
  if (request.method !== "tools/call") return;
  if (request.params.name === "list_agents") {
    send({ jsonrpc: "2.0", id: request.id, result: { structuredContent: { agents: [{
      id: "opaque-1", conversation_key: "socket-1:codex:conversation-1", process_key: "pid-71-start-9",
      provider: "codex", session_id: "conversation-1", title: "Task",
      state: "input", pid: 71, project: "project", cwd: "/tmp/project", pane: "%1", updated_ms: 42,
      detail: "worker-owned field", source: "mcp",
    }] } } });
    return;
  }
  if (request.params.name === "read_agent_messages") {
    const batch = { cursor: "cursor-2", supported: true, untrusted: true, messages: [{ id: "message-1", text: "assistant result" }] };
    send({ jsonrpc: "2.0", id: request.id, result: { content: [{ type: "text", text: JSON.stringify(batch) }] } });
  }
});
`));
  try {
    const agents = await client.call<{ agents: Agent[] }>("list_agents");
    expect(agents.agents).toHaveLength(1);
    expect(agents.agents[0]).toEqual({
      id: "opaque-1",
      conversation_key: "socket-1:codex:conversation-1",
      process_key: "pid-71-start-9",
      provider: "codex",
      session_id: "conversation-1",
      title: "Task",
      state: "input",
      pid: 71,
      project: "project",
      cwd: "/tmp/project",
      pane: "%1",
      updated_ms: 42,
      detail: "worker-owned field",
      source: "mcp",
    });

    const batch = await client.call<MessageBatch>("read_agent_messages", { id: "opaque-1" });
    expect(batch).toEqual({
      cursor: "cursor-2",
      supported: true,
      untrusted: true,
      messages: [{ id: "message-1", text: "assistant result" }],
    });
  } finally {
    await cleanup(client);
  }
});

test("serializes concurrent tool calls on one MCP connection", async () => {
  const client = clientFor(serverScript(String.raw`
let active = false;
let overlap = false;
let order = 0;
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
    return;
  }
  if (request.method === "notifications/initialized") return;
  if (request.method !== "tools/call") return;
  if (active) overlap = true;
  active = true;
  const current = ++order;
  setTimeout(() => {
    active = false;
    send({ jsonrpc: "2.0", id: request.id, result: { structuredContent: { name: request.params.name, order: current, overlap } } });
  }, 20);
});
`));
  try {
    const first = client.call<{ name: string; order: number; overlap: boolean }>("first");
    const second = client.call<{ name: string; order: number; overlap: boolean }>("second");
    const [one, two] = await Promise.all([first, second]);
    expect(one).toEqual({ name: "first", order: 1, overlap: false });
    expect(two).toEqual({ name: "second", order: 2, overlap: false });
  } finally {
    await cleanup(client);
  }
});

test("rejects a failed write once and reconnects without replaying send_message", async () => {
  const directory = mkdtempSync(join(tmpdir(), "muxscope-telegram-mcp-"));
  const log = join(directory, "calls.log");
  writeFileSync(log, "", "utf8");
  const script = serverScript(String.raw`
const fs = require("node:fs");
const log = process.env.MUXSCOPE_TEST_LOG;
function record(name) { fs.appendFileSync(log, name + "\n", "utf8"); }
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
    return;
  }
  if (request.method === "notifications/initialized") return;
  if (request.method !== "tools/call") return;
  record(request.params.name);
  if (request.params.name === "send_message" && fs.readFileSync(log, "utf8").split("\n").filter(Boolean).length === 1) {
    process.exit(0);
    return;
  }
  send({ jsonrpc: "2.0", id: request.id, result: { structuredContent: { agents: [] } } });
});
`);
  const client = clientFor(script, { env: { MUXSCOPE_TEST_LOG: log } });
  try {
    await expect(client.call("send_message", { id: "opaque", text: "one attempt" })).rejects.toThrow();
    const agents = await client.call<{ agents: Agent[] }>("list_agents");
    expect(agents).toEqual({ agents: [] });
    expect(readFileSync(log, "utf8").trim().split("\n")).toEqual(["send_message", "list_agents"]);
  } finally {
    await cleanup(client, directory);
  }
});

test("times out an unanswered request, bounds oversized frames, and does not leak tool errors", async () => {
  const timeoutClient = clientFor(serverScript(String.raw`
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
});
`), { timeoutMs: 1_000 });
  try {
    await expect(timeoutClient.call("never_returns")).rejects.toBeInstanceOf(Error);
  } finally {
    await cleanup(timeoutClient);
  }

  const oversizedClient = clientFor(serverScript(String.raw`
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
    return;
  }
  if (request.method === "notifications/initialized") return;
  if (request.method === "tools/call") process.stdout.write("x".repeat(1024) + "\n");
});
`), { maxFrameBytes: 512 });
  try {
    await expect(oversizedClient.call("too_large")).rejects.toThrow();
  } finally {
    await cleanup(oversizedClient);
  }

  const errorClient = clientFor(serverScript(String.raw`
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
    return;
  }
  if (request.method === "notifications/initialized") return;
  if (request.method === "tools/call") send({ jsonrpc: "2.0", id: request.id, result: {
    isError: true, content: [{ type: "text", text: "untrusted-worker-output" }],
  } });
});
`));
  try {
    let message = "";
    try {
      await errorClient.call("fails");
    } catch (cause) {
      message = String(cause);
    }
    expect(message).toContain("MCP tool failed");
    expect(message).not.toContain("untrusted-worker-output");
  } finally {
    await cleanup(errorClient);
  }
});

test("close prevents lazy connection and later calls", async () => {
  const directory = mkdtempSync(join(tmpdir(), "muxscope-mcp-closed-"));
  const marker = join(directory, "spawned");
  const client = clientFor(serverScript('require("node:fs").writeFileSync(process.env.MUXSCOPE_TEST_MARKER, "started");'),
    { env: { MUXSCOPE_TEST_MARKER: marker } });
  try {
    await client.close();
    await expect(client.call("list_agents")).rejects.toBeInstanceOf(Error);
    expect(existsSync(marker)).toBe(false);
  } finally {
    await cleanup(client, directory);
  }
});

test("decodes fragmented UTF-8 frames without inventing missing domain identities", async () => {
  const client = clientFor(serverScript(String.raw`
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
  } else if (request.method === "tools/call") {
    const bytes = Buffer.from(JSON.stringify({ jsonrpc: "2.0", id: request.id,
      result: { structuredContent: { agents: [{ title: "界🚀", provider: "omp" }] } } }) + "\n");
    let offset = 0;
    const next = () => {
      process.stdout.write(bytes.subarray(offset, ++offset));
      if (offset < bytes.length) setImmediate(next);
    };
    next();
  }
});
`));
  try {
    const value = await client.call<{ agents: Record<string, unknown>[] }>("list_agents");
    expect(value.agents).toEqual([{ title: "界🚀", provider: "omp" }]);
    expect(value.agents[0].id).toBeUndefined();
    expect(value.agents[0].conversation_key).toBeUndefined();
  } finally {
    await client.close();
  }
});

test("EOF rejects the pending call and close terminates its own still-live child", async () => {
  const client = clientFor(serverScript(String.raw`
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    require("node:fs").writeSync(1, JSON.stringify({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } }) + "\n");
  } else if (request.method === "tools/call" && request.params.name === "pid") {
    require("node:fs").writeSync(1, JSON.stringify({ jsonrpc: "2.0", id: request.id, result: { structuredContent: { pid: process.pid } } }) + "\n");
  } else if (request.method === "tools/call") {
    require("node:fs").closeSync(1);
    // The open readline/stdin keeps this child alive without a timer.
  }
});
`), { timeoutMs: 10_000 });
  const { pid } = await client.call<{ pid: number }>("pid");
  try {
    await expect(client.call("end_output")).rejects.toBeInstanceOf(Error);
  } finally {
    await client.close();
  }
  expect(() => process.kill(pid, 0)).toThrow();
});

test("accepts an escaped transcript page duplicated in structured and JSON-text content", async () => {
  const client = clientFor(serverScript(String.raw`
rl.on("line", (line) => {
  const request = JSON.parse(line);
  if (request.method === "initialize") {
    send({ jsonrpc: "2.0", id: request.id, result: { protocolVersion: "2025-11-25" } });
  } else if (request.method === "tools/call") {
    const value = { text: "\u0001".repeat(256 * 1024) };
    send({ jsonrpc: "2.0", id: request.id,
      result: { structuredContent: value, content: [{ type: "text", text: JSON.stringify(value) }] } });
  }
});
`));
  try {
    const result = await client.call<{ text: string }>("read_agent_messages");
    expect(result.text).toBe("\u0001".repeat(256 * 1024));
  } finally {
    await client.close();
  }
});
