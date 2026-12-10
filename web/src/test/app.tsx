// The whole app in a DOM test, linked to the file's mock endpoint (src/test/dom.ts): what an e2e
// spec's `open` does, without a browser. Each `openApp` starts from fresh fixtures and a fresh
// store, as a page load does.
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { IDBFactory } from "fake-indexeddb";
import userEvent from "@testing-library/user-event";
import { vi } from "vitest";
import { MOCK } from "./dom";

export { MOCK };

/** A GET on the mock's test controls (`/say`, `/state`, `/reset`, …), which must succeed. */
export async function mock(path: string): Promise<string> {
  const response = await fetch(`${MOCK}${path}`);
  if (!response.ok) throw new Error(`mock ${path}: ${response.status} ${await response.text()}`);
  return response.text();
}

let last: unknown;

export type Opened = Awaited<ReturnType<typeof openApp>>;

export interface OpenOptions {
  /** localStorage's `vendetta.NAME` values. */
  prefs?: Record<string, string>;
  /** The mock's replies to these requests ("<type>.<action>" or "launch") wait this many ms. */
  delays?: Record<string, number>;
  /** The window's size: 1600 × 1000 unless given, as the e2e specs' desktop. */
  width?: number;
  height?: number;
  /** Before the app loads, after the mock's reset: a mock control such as `/checkouts`. */
  before?: () => Promise<unknown>;
}

/**
 * Opens the app at `route` on fresh fixtures, as `options` say, and waits for the link and the
 * open chat's first page.
 */
export async function openApp(route = "#/", { prefs = {}, delays = {}, width = 1600, height = 1000, before }: OpenOptions = {}) {
  // The last test's page goes, link and all, and with it what the browser kept.
  cleanup();
  (last as { session?: { stop(): void } } | undefined)?.session?.stop();
  globalThis.indexedDB = new IDBFactory();
  await mock("/reset");
  clearSent();
  for (const [request, ms] of Object.entries(delays)) await mock(`/delay?request=${request}&ms=${ms}`);
  await before?.();
  (globalThis as unknown as { happyDOM: { setViewport(size: { width: number; height: number }): void } }).happyDOM.setViewport({ width, height });
  localStorage.clear();
  localStorage.setItem("vendetta.credentials", JSON.stringify({ server: `${MOCK.replace(/^http/, "ws")}/v1`, token: "mock-token" }));
  localStorage.setItem("vendetta.simple", "false");
  for (const [name, value] of Object.entries(prefs)) localStorage.setItem(`vendetta.${name}`, value);
  history.replaceState(null, "", `/${route}`);
  return load();
}

/** Loads the page again, as a reload does: a new store, with what the browser kept (localStorage, IndexedDB). */
export async function reloadApp() {
  cleanup();
  (last as { session?: { stop(): void } } | undefined)?.session?.stop();
  return load();
}

/** The listeners the open page's modules put on the window and document as they loaded. */
const pageListeners: [EventTarget, string, EventListenerOrEventListenerObject, boolean | AddEventListenerOptions | undefined][] = [];

async function recordingListeners<T>(run: () => Promise<T>): Promise<T> {
  const adds = [window, document].map((target) => {
    const add = target.addEventListener;
    target.addEventListener = function (type: string, listener: EventListenerOrEventListenerObject | null, options?: boolean | AddEventListenerOptions) {
      if (listener) pageListeners.push([target, type, listener, options]);
      return add.call(this, type, listener as EventListenerOrEventListenerObject, options);
    };
    return () => (target.addEventListener = add);
  });
  try {
    return await run();
  } finally {
    for (const restore of adds) restore();
  }
}

async function load() {
  // A fresh document root, as a page load has: what the last page set on <html> goes.
  for (const attribute of [...document.documentElement.attributes]) document.documentElement.removeAttribute(attribute.name);
  document.title = "";
  // A fresh store, as a page load makes: the store is the module's. The last page's store goes
  // with its page: its listeners on the window and document (a route change, visibility) too.
  for (const [target, type, listener, options] of pageListeners.splice(0)) target.removeEventListener(type, listener, options);
  vi.resetModules();
  const [{ App }, model] = await recordingListeners(() => Promise.all([import("../App"), import("../model/store")]));
  const user = userEvent.setup({ delay: null });
  last = model.store;
  const view = render(<App />);
  await online();
  await waitFor(() => expectNone(".chat__scroll[data-growing]"));
  return { ...view, user, store: model.store };
}

/** The link is up. */
export const online = () => waitFor(() => expectSome(".link-dot.link-online"), { timeout: 10_000 });

function expectSome(selector: string) {
  if (!document.querySelector(selector)) throw new Error(`no ${selector}`);
}
function expectNone(selector: string) {
  if (document.querySelector(selector)) throw new Error(`${selector} is there`);
}

/** The sidebar's row of a chat titled `title`. */
export function row(title: string | RegExp): HTMLElement {
  const sidebar = document.querySelector<HTMLElement>(".sidebar");
  if (!sidebar) throw new Error("no sidebar");
  const rows = [...sidebar.querySelectorAll<HTMLElement>(".row")].filter((el) => (typeof title === "string" ? el.textContent?.includes(title) : title.test(el.textContent ?? "")));
  if (!rows.length) throw new Error(`no row ${title}`);
  return rows[0];
}

/** Every element matching `selector`, in document order. */
export const all = <T extends Element = HTMLElement>(selector: string, root: ParentNode = document) => [...root.querySelectorAll<T>(selector)];

/** The open screen. */
export const main = () => within(screen.getByRole("main"));

export { screen, waitFor, within };

// What the page sends, every frame on every link since the last `openApp`.
const sent: Record<string, any>[] = [];
const send = WebSocket.prototype.send;
WebSocket.prototype.send = function (data) {
  try {
    if (typeof data === "string") sent.push(JSON.parse(data));
  } catch {}
  return send.call(this, data);
};
export const clearSent = () => void (sent.length = 0);

/** The frames of these types the page has sent since it opened, live: it grows as the page sends. */
export function sentFrames(types: string[]): Record<string, any>[] {
  const now = () => sent.filter((frame) => types.includes(frame.type));
  // `has` too: an array method such as `filter` asks whether each index is there.
  return new Proxy([], { get: (_, key) => Reflect.get(now(), key), has: (_, key) => Reflect.has(now(), key) });
}

/** The arguments of each `agents` request of this action the page has sent since it opened, live. */
export function agentsSent(action: string): Record<string, any>[] {
  const now = () => sent.filter((f) => f.type === "agents" && f.action === action).map((f) => f.args ?? {});
  return new Proxy([], { get: (_, key) => Reflect.get(now(), key), has: (_, key) => Reflect.has(now(), key) });
}

/** The `create` arguments the mock took, in order. */
export const launched = async (): Promise<Record<string, unknown>[]> => JSON.parse(await mock("/launches"));

/** A mock project's record id, which `agents create` names it by (mock/projects.ts). */
export const recordId = (name: string): string => `git:https://forge.example/me/${name}`;

/** The running agent's tool calls in flight, as the server's next topic event lists them. */
export const inFlight = (topic: string, tools: { name: string; detail?: string; done?: boolean }[]) =>
  mock(`/tools?topic=${topic}&tools=${encodeURIComponent(JSON.stringify(tools))}`);

/** An agent's alert falls due (`topic` "" in the root chat, from `origin`). */
export function fireAlert(topic: string, text: string, options: { sound?: string; age?: number; quiet?: boolean; origin?: { kind: string; name: string } } = {}) {
  const query = new URLSearchParams({ topic, text, sound: options.sound ?? "ping", age: String(options.age ?? 0) });
  if (options.quiet) query.set("quiet", "1");
  if (options.origin) query.set("origin_kind", options.origin.kind), query.set("origin_name", options.origin.name);
  return mock(`/alert?${query}`);
}

/** The sidebar's group of a project. */
export const projectGroup = (name: string) => within(screen.getByRole("region", { name }));

/** The new chat screen. */
export const newChatScreen = () => within(screen.getByRole("dialog", { name: "New chat" }));

/** Polls `read` until `check` passes, as Playwright's `expect.poll`. */
export function poll<T>(read: () => T | Promise<T>, check: (value: T) => void, timeout = 5000) {
  return waitFor(async () => check(await read()), { timeout });
}

/** Points the app at another route by setting `location.hash`: happy-dom fires its `hashchange` a moment later, as a browser does. */
export function go(hash: string) {
  location.hash = hash;
}

/** Opens a sidebar row's chat, as a click on the row does. */
export async function openRow(user: Opened["user"], title: string | RegExp) {
  const link = await waitFor(() => {
    const found = row(title).querySelector<HTMLElement>(".row__link");
    if (!found) throw new Error(`no link in row ${title}`);
    return found;
  });
  await user.click(link);
}

/**
 * On the open new chat screen: picks a provider and a project when named, types the
 * first message (a manager's request), and starts it.
 */
export async function startNewChat(user: Opened["user"], { project, provider, text = "Hello" }: { project?: string; provider?: string; text?: string } = {}) {
  const chat = within(await screen.findByRole("dialog", { name: "New chat" }));
  if (provider) {
    await user.click(chat.getByRole("button", { name: /^Provider: / }));
    await user.click(await screen.findByRole("menuitemradio", { name: provider }));
  }
  if (project) {
    await user.click(chat.getByRole("button", { name: /^Project: / }));
    const find = chat.queryByRole("textbox", { name: "Find a project" });
    if (find) await user.type(find, project);
    const named = new RegExp(`^${project.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}\\b`);
    await user.click((await chat.findAllByRole("option", { name: named }))[0]);
  }
  await user.type(chat.getByRole("textbox", { name: /^(First message|Request)$/ }), text);
  await user.click(chat.getByRole("button", { name: /^Start in / }));
}
