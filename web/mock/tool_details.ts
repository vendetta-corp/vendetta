// Tool-call detail fixtures for `tool_detail` requests and `/tool-parts` test scenarios.
import toolPartsFixture from "../../fixtures/kit/tool_parts.json";
import toolDetailsFixture from "./fixtures/tool_details.json";
import type { J } from "./base";
import { emit, out, setState } from "./engine";
import { add, topics } from "./world";

const details = toolDetailsFixture as Record<string, J>;
const overrides: Record<string, J | null> = {};
let delayMs = 0;

/** Answers `tool_detail {request, topic?, key}` with `tool_detail_result`. */
export function handleToolDetail(ws: any, frame: J) {
  const key = String(frame.key ?? "");
  const detail = Object.hasOwn(overrides, key) ? overrides[key] : (details[key] ?? null);
  const reply: J = {
    type: "tool_detail_result",
    request: frame.request,
    key,
    ...(frame.topic !== undefined ? { topic: frame.topic } : {}),
    ...(detail ? { detail } : {}),
  };
  const send = () => out(ws, JSON.stringify(reply));
  if (delayMs > 0) setTimeout(send, delayMs);
  else send();
}

/** Answers `/tool-parts` and `/tool-detail/*` test control routes; undefined for any other path. */
export function toolDetailsRoute(url: URL): Response | undefined {
  if (url.pathname === "/tool-detail/delay") {
    delayMs = Math.max(0, Number(url.searchParams.get("ms") ?? 0));
    return new Response(String(delayMs));
  }
  if (url.pathname === "/tool-detail/set") {
    const key = url.searchParams.get("key") ?? "";
    if (!key) return new Response("missing key", { status: 400 });
    if (url.searchParams.has("absent")) {
      overrides[key] = null;
      return new Response("ok");
    }
    const base = structuredClone(overrides[key] ?? details[key] ?? { key, name: "Bash", status: "ok", input: [] }) as J;
    const status = url.searchParams.get("status");
    const input = url.searchParams.get("input");
    const output = url.searchParams.get("output");
    if (status) base.status = status;
    if (input !== null) base.input = [{ label: "command", text: input, style: "code" }];
    if (output !== null) base.output = output;
    if (url.searchParams.has("input_truncated")) base.input_truncated = url.searchParams.get("input_truncated") !== "0";
    if (url.searchParams.has("output_truncated")) base.output_truncated = url.searchParams.get("output_truncated") !== "0";
    overrides[key] = base;
    return new Response("ok");
  }
  if (url.pathname !== "/tool-parts") return undefined;
  const topic = url.searchParams.get("topic") ?? "t1";
  if (!topics[topic]) return new Response("no such topic", { status: 404 });
  setState(topic, "running");
  const base = structuredClone(toolPartsFixture.cases[0].messages[0]) as J;
  delete base.id;
  if (url.searchParams.has("extra")) {
    const extraLines = [
      "⏺ Bash(cargo test --workspace)\uFDD1krun1\uFDD1",
      "⏺ Bash(cargo clippy --all-targets)\uFDD1kfail1\uFDD1",
      "⏺ Grep(tool_detail)\uFDD1ktrunc1\uFDD1",
      "⏺ Read(src/gone.rs)\uFDD1kmiss1\uFDD1",
      "⏺ Agent “Fix the retry test”\uFDD1kagent1\uFDD1",
    ].join("\n\n");
    base.responses[0] = `${base.responses[0]}\n\n${extraLines}`;
  }
  if (url.searchParams.has("long")) {
    // A long first text part among tool lines and a card: it cuts as plain text does.
    const story = Array.from({ length: 80 }, (_, n) => `Line ${n} of a long account of what the agent found.`).join("\n\n");
    base.responses[0] = `${story}\n\n${base.responses[0]}`;
  }
  const message = add({ ...base, topic, ts: Date.now() });
  emit({ type: "message", message });
  return new Response(message.id);
}

export function resetToolDetails() {
  for (const k of Object.keys(overrides)) delete overrides[k];
  delayMs = 0;
}
