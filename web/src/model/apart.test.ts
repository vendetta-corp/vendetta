import { describe, expect, it } from "vitest";
import html from "../../index.html?raw";
import { origins, policyFor } from "./apart";

describe("the policy a page at its own address gives itself", () => {
  it("names the paired hosts alone, in the directives that name hosts", () => {
    const policy = policyFor(["wss://hub.example/v1", "ws://127.0.0.1:8743/v1", "wss://hub.example/v1"]);
    const hosts = "wss://hub.example https://hub.example ws://127.0.0.1:8743 http://127.0.0.1:8743";
    expect(policy).toBe(
      [`img-src 'self' blob: data: ${hosts}`, `media-src 'self' blob: data: ${hosts}`, `connect-src 'self' blob: wss://api.elevenlabs.io ${hosts}`].join("; "),
    );
  });

  it("takes no address that would widen it", () => {
    for (const address of ["wss://*/v1", "wss://*.example/v1", "wss://a; script-src x/v1", "https://a/v1", "javascript:1", "", "wss://a,b/v1"]) expect(origins(address), address).toEqual([]);
    expect(origins("wss://user:secret@a.example:444/v1?x#y")).toEqual(["wss://a.example:444", "https://a.example:444"]);
  });
});

it("a page a computer serves is no app to install: crates/web/build.rs adds that to its own", () => {
  expect(html).not.toMatch(/rel="(manifest|apple-touch-icon)"/);
});
