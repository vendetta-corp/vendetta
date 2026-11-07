import { describe, expect, it } from "vitest";
import { type AskOutcome, MediaGrants } from "./media";

function grants(answers: (blob: string, n: number) => AskOutcome, at = { now: 1_000_000, epoch: "e1", online: true }) {
  const asked: string[] = [];
  const waits: ((o: AskOutcome) => void)[] = [];
  let manual = false;
  const g = new MediaGrants({
    ask: (blob) => {
      asked.push(blob);
      if (manual) return new Promise((resolve) => waits.push(resolve));
      return Promise.resolve(answers(blob, asked.length));
    },
    endpoint: () => "wss://box/v1",
    epoch: () => at.epoch,
    online: () => at.online,
    now: () => at.now,
  });
  return { g, asked, at, hold: () => (manual = true), release: (o: AskOutcome) => waits.splice(0).forEach((w) => w(o)) };
}

const url = (path: string, expires: number): AskOutcome => ({ kind: "done", value: { type: "media_result", request: "r", ok: true, url: path, expires_ms: expires } });

describe("MediaGrants", () => {
  it("reuses one URL per blob until five minutes before it expires", async () => {
    const { g, asked, at } = grants((blob, n) => url(`/media/${n}/${blob}`, at.now + 3_600_000));
    expect(await g.grant("m-a")).toEqual({ kind: "url", url: "https://box/media/1/m-a", expires: 1_000_000 + 3_600_000 });
    expect((await g.grant("m-a")).kind).toBe("url");
    expect(asked).toEqual(["m-a"]);
    at.now += 55 * 60_000 - 1;
    expect(await g.grant("m-a")).toMatchObject({ url: "https://box/media/1/m-a" });
    at.now += 1;
    expect(await g.grant("m-a")).toMatchObject({ url: "https://box/media/2/m-a" });
    expect(asked).toEqual(["m-a", "m-a"]);
  });

  it("joins a request under way rather than asking twice", async () => {
    const t = grants(() => url("/x", 0));
    t.hold();
    const one = t.g.grant("m-a");
    const two = t.g.grant("m-a", true);
    t.release(url("/media/j", t.at.now + 3_600_000));
    expect(await one).toEqual(await two);
    expect(t.asked).toEqual(["m-a"]);
  });

  it("asks afresh after a 404 drops the URL, or when told to", async () => {
    const { g, asked, at } = grants((_, n) => url(`/media/${n}`, at.now + 3_600_000));
    await g.grant("m-a");
    g.drop("m-a");
    expect(await g.grant("m-a")).toMatchObject({ url: "https://box/media/2" });
    expect(await g.grant("m-a", true)).toMatchObject({ url: "https://box/media/3" });
    expect(asked.length).toBe(3);
  });

  it("keeps a gone copy gone, without asking again", async () => {
    const { g, asked } = grants(() => ({ kind: "done", value: { type: "media_result", request: "r", ok: false, gone: true, message: "No longer kept" } }));
    expect(await g.grant("m-a")).toEqual({ kind: "gone", message: "No longer kept" });
    expect(await g.grant("m-a", true)).toEqual({ kind: "gone", message: "No longer kept" });
    g.drop("m-a");
    expect((await g.grant("m-a")).kind).toBe("gone");
    expect(asked.length).toBe(1);
  });

  it("forgets a refusal, so the next play asks again", async () => {
    const { g, asked, at } = grants((_, n) => (n === 1 ? { kind: "uncertain", message: "late" } : url("/ok", at.now + 3_600_000)));
    expect(await g.grant("m-a")).toEqual({ kind: "refused", message: "Muxscope didn't answer." });
    expect((await g.grant("m-a")).kind).toBe("url");
    expect(asked.length).toBe(2);
  });

  it("asks nothing offline", async () => {
    const t = grants(() => url("/x", 0));
    t.at.online = false;
    expect(await t.g.grant("m-a")).toEqual({ kind: "refused", message: "Offline" });
    expect(t.asked).toEqual([]);
  });

  it("forgets every URL when the server restarts or the app unpairs", async () => {
    const { g, asked, at } = grants((_, n) => url(`/media/${n}`, at.now + 3_600_000));
    await g.grant("m-a");
    at.epoch = "e2";
    expect(g.held("m-a")).toBeUndefined();
    expect(await g.grant("m-a")).toMatchObject({ url: "https://box/media/2" });
    g.clear();
    expect(await g.grant("m-a")).toMatchObject({ url: "https://box/media/3" });
    expect(asked.length).toBe(3);
  });

  it("never keeps a URL granted by a server since replaced", async () => {
    const t = grants(() => url("/x", 0));
    t.hold();
    const pending = t.g.grant("m-a");
    t.at.epoch = "e2";
    t.release(url("/media/old", t.at.now + 3_600_000));
    expect((await pending).kind).toBe("url");
    expect(t.g.held("m-a")).toBeUndefined();
  });
});
