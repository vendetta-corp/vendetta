import { describe, expect, it } from "vitest";
import { decodeKey } from "../model/push";
import * as chat from "./chatState";
import type * as Wire from "./wire";

const base: Wire.Features = { personal_hub: false, narration: false, narration_rewrite: false, voice_max_seconds: 900 };
const snapshot = (features: Partial<Wire.Features>) =>
  chat.apply(chat.emptyState(), { type: "snapshot", epoch: "e", seq: 1, device: "d", features: { ...base, ...features }, groups: [], topics: [], messages: [], root_read: "0", queues: [] })[0];

describe("Web Push from the server", () => {
  it("keeps the server's key while it offers Web Push, and forgets it when a welcome has none", () => {
    expect(snapshot({}).webPushKey).toBeUndefined();
    const offered = snapshot({ web_push_key: "BKey" });
    expect(offered.webPushKey).toBe("BKey");
    const [welcomed] = chat.apply(offered, { type: "welcome", epoch: "e", seq: 1, device: "d", features: base });
    expect(welcomed.webPushKey).toBeUndefined();
  });

  it("reads registration replies as effects", () => {
    expect(chat.apply(chat.emptyState(), { type: "web_push_registered" })[1]).toEqual([{ type: "webPushRegistered" }]);
    expect(chat.apply(chat.emptyState(), { type: "web_push_unregistered" })[1]).toEqual([{ type: "webPushUnregistered" }]);
  });

  it("decodes the key as base64url, padded or not", () => {
    expect(Array.from(decodeKey("BAEC_-8"))).toEqual([4, 1, 2, 255, 239]);
    expect(Array.from(decodeKey("BAEC_-8="))).toEqual([4, 1, 2, 255, 239]);
  });
});
