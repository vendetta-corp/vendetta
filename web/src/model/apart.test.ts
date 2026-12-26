import { describe, expect, it, vi } from "vitest";
import html from "../../index.html?raw";
import { Endpoints } from "../kit/connect";
import { origins, policyFor, reloadReaches, serversOf } from "./apart";
import { writeLocal } from "./storage";

describe("the policy a page at its own address gives itself", () => {
  it("names the paired hosts alone, in the directives that name hosts", () => {
    const policy = policyFor(["wss://hub.example/v1", "ws://127.0.0.1:8743/v1", "wss://hub.example/v1"]);
    const hosts = "wss://hub.example https://hub.example ws://127.0.0.1:8743 http://127.0.0.1:8743";
    expect(policy).toBe(
      [`img-src 'self' blob: data: ${hosts}`, `media-src 'self' blob: data: ${hosts}`, `connect-src 'self' blob: wss://api.elevenlabs.io ${hosts}`].join("; "),
    );
  });

  it("keeps the worker the page fell back to, whose own list names no address", () => {
    const endpoints = new Endpoints("wss://hub.example/v1", { fallback: 10, retry: 1000 });
    endpoints.workers([{ id: "a", name: "a", os: "linux", url: "wss://a.example/v1", state: "linked" }]);
    endpoints.target(0);
    endpoints.failed(5);
    const direct = endpoints.target(20).worker?.url;
    expect(direct).toBe("wss://a.example/v1");
    endpoints.workers([{ id: "a", name: "a", os: "linux", state: "unreachable" }]);
    expect(serversOf("wss://hub.example/v1", endpoints.save())).toEqual(["wss://hub.example/v1", direct]);
    expect(serversOf("wss://hub.example/v1", null)).toEqual(["wss://hub.example/v1"]);
  });

  it("takes no address that would widen it", () => {
    for (const address of ["wss://*/v1", "wss://*.example/v1", "wss://a; script-src x/v1", "https://a/v1", "javascript:1", "", "wss://a,b/v1"]) expect(origins(address), address).toEqual([]);
    expect(origins("wss://user:secret@a.example:444/v1?x#y")).toEqual(["wss://a.example:444", "https://a.example:444"]);
  });

  it("is reloaded for another worker only once its address is saved, not again and again with a full storage", () => {
    let full = true;
    const kept = new Map<string, string>();
    vi.stubGlobal("localStorage", {
      getItem: (name: string) => kept.get(name) ?? null,
      setItem: (name: string, value: string) => {
        if (full) throw new Error("full");
        kept.set(name, value);
      },
    });
    const saved = JSON.stringify({ listed: [{ id: "a", url: "wss://a.example/v1" }] });
    writeLocal("endpoints", saved);
    expect(reloadReaches("wss://hub.example/v1", "wss://a.example/v1")).toBe(false);
    full = false;
    writeLocal("endpoints", saved);
    expect(reloadReaches("wss://hub.example/v1", "wss://a.example/v1")).toBe(true);
    vi.unstubAllGlobals();
  });
});

it("a page a computer serves is no app to install: crates/web/build.rs adds that to its own", () => {
  expect(html).not.toMatch(/rel="(manifest|apple-touch-icon)"/);
});
