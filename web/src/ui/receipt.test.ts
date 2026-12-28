// An accepted prompt's receipt mark: Queued, and a quiet Cancelled mark, without Resend, once taken back.
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { Message } from "../kit/models";

const fake = vi.hoisted(() => ({
  state: { topics: { t1: { state: "running" } } as Record<string, { state: string }> },
  link: { kind: "online" },
  history: [{ topic: "t1", provider: "claude" }],
  harnesses: [{ id: "claude", capabilities: ["delivers_now"] }],
}));

vi.mock("../model/store", () => ({
  UNCONFIRMED: "unconfirmed",
  store: { press: () => true, subscribe: () => () => {}, onUnpair: () => {} },
  useApp: <T,>(select: (s: typeof fake) => T): T => select(fake),
}));

const { DeliveryMark, SEND_NOW } = await import("./MessageRow");
const { CANCEL_WAITING } = await import("../model/store/types");

const owner = (extra: Partial<Message>): Message =>
  ({ id: "5", topic: "t1", from: "owner", ts: 1, kind: "text", text: "Shorter", format: "plain", bold: [], buttons: [], replyPrompt: false, blobs: [], delivery: "accepted", ...extra }) as Message;
const mark = (extra: Partial<Message>) => renderToStaticMarkup(createElement(DeliveryMark, { message: owner(extra) }));

describe("receipt mark", () => {
  it("marks a waiting prompt with no buttons: Send now and Cancel are its queue card's", () => {
    const html = mark({ receipt: "waiting", cancellable: true });
    expect(html).toContain("Queued");
    expect(html).not.toContain("<button");
    expect(CANCEL_WAITING).toBe("n:cancel");
    expect(SEND_NOW).toBe("n:now");
  });

  it("says what a waiting prompt waits for, where Vendetta knows it", () => {
    const html = mark({ receipt: "waiting", reason: "Waiting: Claude is between two steps" });
    expect(html).toContain("Waiting: Claude is between two steps");
    expect(html).not.toContain("Queued");
    expect(mark({ receipt: "read", reason: "Waiting: Claude is between two steps" })).not.toContain("Waiting");
  });

  it("marks a cancelled prompt quietly, with no Resend", () => {
    const html = mark({ receipt: "cancelled", resendText: "Shorter" });
    expect(html).toContain("Cancelled");
    expect(html).toContain('class="receipt"');
    expect(html).not.toContain("receipt--dropped");
    expect(html).not.toContain("Resend");
    expect(html).not.toContain("<button");
  });
});
