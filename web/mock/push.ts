// Web Push in the mock: the server's key, and the subscriptions devices send,
// which `/web-push` lists and `/web-push?clear` forgets.
import { generateKeyPairSync } from "node:crypto";

const { publicKey } = generateKeyPairSync("ec", { namedCurve: "P-256" });
const jwk = publicKey.export({ format: "jwk" });
/** The VAPID public key, uncompressed and base64url, as `features.web_push_key` carries it. */
export const WEB_PUSH_KEY = Buffer.concat([Buffer.from([4]), Buffer.from(jwk.x!, "base64url"), Buffer.from(jwk.y!, "base64url")]).toString("base64url");

/** Each `web_push_subscribe` and `web_push_unsubscribe` in order. */
export const pushFrames: Record<string, unknown>[] = [];

/** Answers a Web Push frame as the plugin does, or false for any other frame. */
export function handlePush(frame: Record<string, unknown>, reply: (text: string) => void): boolean {
  if (frame.type === "web_push_subscribe") {
    pushFrames.push(frame);
    if (frame.key !== WEB_PUSH_KEY) reply(JSON.stringify({ type: "error", message: "The subscription is for another server key" }));
    else reply(JSON.stringify({ type: "web_push_registered" }));
    return true;
  }
  if (frame.type === "web_push_unsubscribe") {
    pushFrames.push(frame);
    reply(JSON.stringify({ type: "web_push_unregistered" }));
    return true;
  }
  return false;
}

export function pushRoute(url: URL): Response | undefined {
  if (url.pathname !== "/web-push") return undefined;
  if (url.searchParams.has("clear")) pushFrames.length = 0;
  return Response.json(pushFrames);
}
