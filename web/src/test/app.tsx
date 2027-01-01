// The whole app in a DOM test, linked to the file's mock endpoint (src/test/dom.ts): what an e2e
// spec's `open` does, without a browser. Each `openApp` starts from fresh fixtures and a fresh
// store, as a page load does.
import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import { IDBFactory } from "fake-indexeddb";
import userEvent from "@testing-library/user-event";
import { expect, vi } from "vitest";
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
  /** localStorage's `vendetta.NAME` values; one kept for the server alone is `mock.NAME`. */
  prefs?: Record<string, string>;
  /** The mock's replies to these requests ("<type>.<action>" or "launch") wait this many ms. */
  delays?: Record<string, number>;
  /** The window's size: 1600 × 1000 unless given, as the e2e specs' desktop. */
  width?: number;
  height?: number;
  /** Before the app loads, after the mock's reset: a mock control such as `/checkouts`. */
  before?: () => Promise<unknown>;
  /** How long a request's answers hold still (`KIT.answerGuardMs`), in ms: they take a press at once unless given. */
  answersHold?: number;
}

/** The open page goes, link and all, and saves nothing more: a save it had put off would replace what the next page kept. */
function closePage() {
  cleanup();
  const page = last as { session?: { stop(): void }; over: boolean } | undefined;
  if (!page) return;
  page.session?.stop();
  page.over = true;
}

/**
 * Opens the app at `route` on fresh fixtures, as `options` say, and waits for the link and the
 * open chat's first page.
 */
export async function openApp(route = "#/", { prefs = {}, delays = {}, width = 1600, height = 1000, before, answersHold = 0 }: OpenOptions = {}) {
  // The last test's page goes, link and all, and with it what the browser kept.
  closePage();
  globalThis.indexedDB = new IDBFactory();
  await mock("/reset");
  clearSent();
  for (const [request, ms] of Object.entries(delays)) await mock(`/delay?request=${request}&ms=${ms}`);
  await before?.();
  (globalThis as unknown as { happyDOM: { setViewport(size: { width: number; height: number }): void } }).happyDOM.setViewport({ width, height });
  localStorage.clear();
  sessionStorage.clear();
  localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "mock", server: `${MOCK.replace(/^http/, "ws")}/v1`, token: "mock-token" }]));
  // The tests of the project tree start there; By state, the default, is a pref away (`listBy`).
  localStorage.setItem("vendetta.listBy", JSON.stringify("project"));
  // Tests open with the manual project folding; the follow-the-screen option is set where it is tested.
  for (const [name, value] of Object.entries({ followProjects: "false", ...prefs })) localStorage.setItem(`vendetta.${name}`, value);
  history.replaceState(null, "", `/${route}`);
  return load(answersHold);
}

/** Loads the page again, as a reload does: a new store, with what the browser kept (localStorage, IndexedDB). Without `link`, on a server that does not answer. */
export async function reloadApp({ link = true } = {}) {
  closePage();
  return load(0, link);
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

async function load(answersHold = 0, link = true) {
  // A fresh document root, as a page load has: what the last page set on <html> goes.
  for (const attribute of [...document.documentElement.attributes]) document.documentElement.removeAttribute(attribute.name);
  document.body.inert = false;
  document.title = "";
  // A fresh store, as a page load makes: the store is the module's. The last page's store goes
  // with its page: its listeners on the window and document (a route change, visibility) too.
  for (const [target, type, listener, options] of pageListeners.splice(0)) target.removeEventListener(type, listener, options);
  vi.resetModules();
  const [{ App }, model, { KIT }] = await recordingListeners(() => Promise.all([import("../App"), import("../model/store"), import("../kit/constants")]));
  KIT.answerGuardMs = answersHold;
  // Speech is noticed here as it begins.
  const page = globalThis as { VENDETTA_TEST?: Record<string, unknown> };
  page.VENDETTA_TEST = { SPEECH_LAG_MS: 0, ...page.VENDETTA_TEST };
  const user = userEvent.setup({ delay: null });
  last = model.store;
  const view = render(<App />);
  if (link) await online();
  await waitFor(() => expectNone(".chat__scroll[data-growing]"));
  return { ...view, user, store: model.store };
}

/** The link is up. */
export const online = () => waitFor(() => expectSome('[data-link="online"]'), { timeout: 10_000 });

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

/** Opens a photo over the page: `openMedia` is the open page's own, from "../model/viewer". */
export const openPhoto = (openMedia: typeof import("../model/viewer").openMedia) =>
  openMedia({ items: [{ id: "p1", blob: { id: "p1", mime: "image/png", size: 1, width: 40, height: 30 } }], start: "p1" });

/** Every element matching `selector`, in document order. */
export const all = <T extends Element = HTMLElement>(selector: string, root: ParentNode = document) => [...root.querySelectorAll<T>(selector)];

/** The open screen. */
export const main = () => within(screen.getByRole("main"));

export { screen, waitFor, within };

export interface SentArgs extends Record<string, unknown> {
  topic?: string;
  until_ms?: number;
}

export interface SentFrame extends Record<string, unknown> {
  type?: string;
  action?: string;
  args?: SentArgs;
  blob?: string;
  text?: string;
  data?: string;
  reads?: unknown[];
}

// What the page sends, every frame on every link since the last `openApp`.
const sent: SentFrame[] = [];
const send = WebSocket.prototype.send;
WebSocket.prototype.send = function (data) {
  try {
    if (typeof data === "string") {
      const parsed: unknown = JSON.parse(data);
      if (parsed && typeof parsed === "object") sent.push(parsed as SentFrame);
    }
  } catch {}
  return send.call(this, data);
};
export const clearSent = () => void (sent.length = 0);

/** The frames of these types the page has sent since it opened, live: it grows as the page sends. */
export function sentFrames(types: string[]): SentFrame[] {
  const now = () => sent.filter((frame) => typeof frame.type === "string" && types.includes(frame.type));
  // `has` too: an array method such as `filter` asks whether each index is there.
  return new Proxy([], { get: (_, key) => Reflect.get(now(), key), has: (_, key) => Reflect.has(now(), key) });
}

/** The arguments of each `agents` request of this action the page has sent since it opened, live. */
export function agentsSent(action: string): SentArgs[] {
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

/** Opens a project's page from its sidebar header's menu: `within` is its group or header. */
export async function openProject(user: Opened["user"], within: ParentNode) {
  await user.click(within.querySelector<HTMLElement>(".project__more")!);
  await user.click(await screen.findByRole("menuitem", { name: "Open project" }));
}

/** The new chat screen. */
export const newChatScreen = () => within(screen.getByRole("dialog", { name: /^New (agent|manager)$/ }));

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
  const chat = within(await screen.findByRole("dialog", { name: "New agent" }));
  if (provider) {
    await user.click(await chat.findByRole("button", { name: /^Harness: / }));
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
  await user.click(chat.getByRole("button", { name: /^Start the (agent|manager) in / }));
}

/** Runs an action from the palette (Ctrl+K, `>`, the action's name, Enter): what the sidebar's old strip and nav did. */
export async function doAction(user: Opened["user"], name: string) {
  await user.keyboard("{Control>}k{/Control}");
  const palette = within(await screen.findByRole("dialog", { name: "Search" }));
  await user.type(palette.getByRole("combobox"), `>${name}`);
  const options = within(palette.getByRole("listbox")).getAllByRole("option");
  await user.click(options.find((o) => o.textContent?.toLowerCase().startsWith(name.toLowerCase())) ?? options[0]);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
}

/** Shows History in the sidebar, as its key does. */
export const showHistory = (user: Opened["user"]) => doAction(user, "History");

/** Starts choosing agents on the list. */
export const startSelecting = (user: Opened["user"]) => doAction(user, "Select agents");

/** A plugin's screen entry (`nav`) by its label, as the palette lists it: its status and count; none when the plugin is off. */
export function navEntry(label: string) {
  const list = (last as { uiContributions(): { slot?: string; label: string; status?: { text: string; tone?: string }; badge?: number; on: unknown }[] }).uiContributions();
  return list.find((c) => "page" in (c.on as object) && c.label.includes(label) && (c as { slot?: string }).slot !== "chat_menu");
}

/** The title of the open chat, `name`'s where several are: the button that opens the chat's menu. */
export const chatTitle = (name?: string) => screen.getByRole("main", name === undefined ? {} : { name }).querySelector<HTMLElement>(".chat__about")!;

/** Opens the info window of the open chat, from Details in its title's menu: a window under it, on a phone a sheet. */
export async function openAbout(user: Opened["user"], name: string) {
  await user.click(chatTitle(name));
  await user.click(await screen.findByRole("menuitem", { name: "Details" }));
  return screen.findByRole("dialog", { name: (n) => n === `About ${name}` || n === name });
}

/** The strip on the open chat's message box: what its agent is at; none while it is simply ready. */
export const strip = () => document.querySelector<HTMLElement>(".strip");

/** Opens the new agent flow from the chat list's header. */
export async function newAgent(user: Opened["user"]) {
  await user.click(within(document.querySelector<HTMLElement>(".list-head")!).getByRole("button", { name: "New agent" }));
}

/** Normal folds tool calls into run lines: open them until `find` shows what a test wants (the lines come and go as the chat loads). */
export async function openRuns(user: { click: (el: Element) => Promise<void> }, find: () => Element | null) {
  await waitFor(
    async () => {
      if (find()) return;
      for (const line of document.querySelectorAll<HTMLElement>('.tool-run__line[aria-expanded="false"]')) await user.click(line);
      expect(find()).not.toBeNull();
    },
    { timeout: 8000 },
  );
}
