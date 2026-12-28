// The page's first script: a press the app got instead of the page, and saved state before it is read.
import { expect, test, vi } from "vitest";
import { pageScript } from "./pages";

/** The classes of a channel that works; happy-dom's of these names are others. */
const real = () =>
  new Promise<void>((done) => {
    const { port1, port2 } = new MessageChannel();
    vi.stubGlobal("MessagePort", port1.constructor);
    port1.onmessage = (event) => {
      vi.stubGlobal("MessageEvent", event.constructor);
      port1.close();
      done();
    };
    port2.postMessage(0);
  });

/** Runs the script in this document; the app's end of its channel. */
async function run(): Promise<MessagePort> {
  await real();
  const said = vi.spyOn(window.parent, "postMessage").mockImplementation(() => undefined);
  new Function(pageScript("token"))();
  const [, , ports] = said.mock.calls[0] as unknown as [unknown, string, MessagePort[]];
  said.mockRestore();
  return ports[0];
}

test("a press handed to the page clicks and focuses what is there, and counts as the owner's", async () => {
  document.body.innerHTML = `<a id="link" href="#x"><b id="words">Go</b></a><p id="plain">Text</p>`;
  const at = (id: string) => document.getElementById(id)!;
  const clicked: string[] = [];
  document.body.addEventListener("click", (event) => clicked.push((event.target as Element).id));
  let under: Element | null = at("words");
  const looked = vi.fn((_x: number, _y: number) => under);
  document.elementFromPoint = looked;
  const port = await run();
  const told: Record<string, unknown>[] = [];
  port.onmessage = (event) => void told.push(event.data);
  const { vendetta } = window as unknown as { vendetta: { send(text: string): Promise<unknown> } };
  await expect(vendetta.send("too early")).rejects.toThrow("only within 5 seconds");

  port.postMessage({ method: "press", x: 12, y: 34 });
  await vi.waitFor(() => expect(clicked).toEqual(["words"]));
  expect(looked).toHaveBeenCalledWith(12, 34);
  expect(document.activeElement).toBe(at("link"));
  void vendetta.send("Logged");
  await vi.waitFor(() => expect(told).toContainEqual(expect.objectContaining({ method: "send", text: "Logged" })));

  // Where nothing takes focus it stays, and where nothing is nothing is clicked.
  under = at("plain");
  port.postMessage({ method: "press", x: 1, y: 1 });
  await vi.waitFor(() => expect(clicked).toEqual(["words", "plain"]));
  expect(document.activeElement).toBe(at("link"));
  under = null;
  port.postMessage({ method: "press", x: 1, y: 1 });
  await vi.waitFor(() => expect(looked).toHaveBeenCalledTimes(3));
  expect(clicked).toHaveLength(2);
  port.close();
});

test("a page is shown once its saved state is read, and saves nothing over it before", async () => {
  let paint = () => {};
  vi.stubGlobal(
    "PerformanceObserver",
    class {
      constructor(drawn: (list: unknown, observer: unknown) => void) {
        paint = () => drawn(undefined, this);
      }
      observe() {}
      disconnect() {}
    },
  );
  const port = await run();
  const told: Record<string, unknown>[] = [];
  port.onmessage = (event) => void told.push(event.data);
  const { state } = (window as unknown as { vendetta: { state: { load(): Promise<unknown>; save(value: unknown): Promise<unknown> } } }).vendetta;
  const asked = async (method: string, count: number) => {
    await vi.waitFor(() => expect(told.filter((m) => m.method === method)).toHaveLength(count));
    return told.findLast((m) => m.method === method)!.id;
  };

  const failing = state.load();
  paint();
  await expect(state.save({ sets: [2] })).rejects.toThrow("has not loaded yet");
  const first = await asked("load", 1);
  expect(told.map((m) => m.method)).not.toContain("shown");
  port.postMessage({ id: first, ok: false, message: "Offline" });
  await expect(failing).rejects.toThrow("Offline");
  // Shown, so it can say so; what was saved is still unknown.
  await asked("shown", 1);
  await expect(state.save({ sets: [2] })).rejects.toThrow("has not loaded yet");

  const loading = state.load();
  port.postMessage({ id: await asked("load", 2), ok: true, value: { sets: [1] } });
  await expect(loading).resolves.toEqual({ sets: [1] });
  void state.save({ sets: [1, 2] });
  await asked("save", 1);
  expect(told.filter((m) => m.method === "save" || m.method === "shown")).toEqual([{ method: "shown" }, expect.objectContaining({ json: '{"sets":[1,2]}' })]);
  port.close();
});

test("a press that began before the page could hear it does not reach it, a later one does", async () => {
  document.body.innerHTML = `<button id="yes">Approve</button>`;
  const heard: string[] = [];
  for (const kind of ["pointerup", "click"]) document.body.addEventListener(kind, () => heard.push(kind));
  const port = await run();
  // As the browser's own: a script's events are never trusted.
  const browser = (kind: string, fields: Record<string, unknown> = {}) => {
    const event = new Event(kind, { bubbles: true, cancelable: true });
    for (const [name, value] of Object.entries({ isTrusted: true, ...fields })) Object.defineProperty(event, name, { value });
    document.getElementById("yes")!.dispatchEvent(event);
    return event;
  };
  browser("pointerup", { pointerType: "touch" });
  expect(browser("click", { pointerType: "touch" }).defaultPrevented).toBe(true);
  expect(heard).toEqual([]);
  // A key's click, or a screen reader's, has no pointer.
  browser("click", { pointerType: "" });
  expect(heard).toEqual(["click"]);
  browser("pointerdown", { pointerType: "touch" });
  browser("pointerup", { pointerType: "touch" });
  browser("click", { pointerType: "touch" });
  expect(heard).toEqual(["click", "pointerup", "click"]);
  port.close();
});
