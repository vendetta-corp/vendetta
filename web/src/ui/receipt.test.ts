// An accepted prompt's receipt mark: Cancel beside a waiting one Vendetta can still
// keep from the agent, and a quiet Cancelled mark, without Resend, once taken back.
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

const { CANCEL_WAITING, DeliveryMark, SEND_NOW } = await import("./MessageRow");

const owner = (extra: Partial<Message>): Message =>
  ({ id: "5", topic: "t1", from: "owner", ts: 1, kind: "text", text: "Shorter", format: "plain", bold: [], buttons: [], replyPrompt: false, blobs: [], delivery: "accepted", ...extra }) as Message;
const mark = (extra: Partial<Message>) => renderToStaticMarkup(createElement(DeliveryMark, { message: owner(extra) }));

describe("receipt mark", () => {
  it("offers Cancel after Send now on a cancellable waiting prompt", () => {
    const html = mark({ receipt: "waiting", cancellable: true });
    expect(html).toContain("Waiting");
    expect(html).toMatch(/Send now<\/button>.*data-testid="cancel-waiting"/);
    expect(html).toMatch(/<button type="button" class="receipt__resend" title="Takes it back; it is never sent" aria-label="Cancel this message" data-testid="cancel-waiting">Cancel<\/button>/);
    expect(CANCEL_WAITING).toBe("n:cancel");
    expect(SEND_NOW).toBe("n:now");
  });

  it("offers Cancel without Send now, and none on a waiting prompt that is not cancellable", () => {
    fake.state.topics.t1.state = "idle";
    try {
      const html = mark({ receipt: "waiting", cancellable: true });
      expect(html).not.toContain("Send now");
      expect(html).toContain('data-testid="cancel-waiting"');
      expect(mark({ receipt: "waiting" })).not.toContain("cancel-waiting");
    } finally {
      fake.state.topics.t1.state = "running";
    }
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
