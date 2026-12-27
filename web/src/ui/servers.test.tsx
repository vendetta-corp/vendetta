// A page at an address of its own, paired with several servers: which one it is on, choosing another,
// and what is unsent waiting for its own. Both servers here are the file's mock, under two names.
import { readFileSync } from "node:fs";
import { createStore, get, keys, delMany, update } from "idb-keyval";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { MOCK, all, mock, online, openApp, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

const at = (host: string) => MOCK.replace(/^http:\/\/[^:]+/, `ws://${host}`) + "/v1";
const SERVERS = [
  { key: "one", server: at("127.0.0.1"), token: "mock-token" },
  { key: "two", server: at("localhost"), token: "mock-token" },
];
const OFF = { key: "off", server: "ws://127.0.0.1:9/v1", token: "mock-token" };

/** What waits for the first server, and the same as if it had waited `hours` longer. */
const state = () => createStore("vendetta-state.one", "kv");
type Held = Record<string, { at: number; device?: string; message?: { text: string } }>;
const kept = async () => (await get<Held>("held", state())) ?? {};
const older = (hours: number) => update<Held>("held", (held) => Object.fromEntries(Object.entries(held!).map(([id, send]) => [id, { ...send, at: send.at - hours * 60 * 60 * 1000 }])), state());

type User = Awaited<ReturnType<typeof openApp>>["user"];
const mine = (text: string) => all(".message--owner").filter((el) => el.textContent?.includes(text));
const heard = async (): Promise<string[]> => JSON.parse(await mock("/link")).heard;
const reload = vi.fn();

beforeEach(() => {
  reload.mockReset();
  Object.defineProperty(location, "reload", { configurable: true, value: reload });
});

const open = (route = "#/topic/t4", servers: object[] = SERVERS, options: Parameters<typeof openApp>[1] = {}) => openApp(route, { apart: true, ...options, prefs: { servers: JSON.stringify(servers), server: '"one"', ...options.prefs } });

/** Chooses `name` in the list, and loads the page the browser would. */
async function choose(user: User, name: string, options?: Parameters<typeof reloadApp>[0]) {
  await user.click(document.querySelector<HTMLElement>(".server-line")!);
  const dialog = await screen.findByRole("dialog", { name: "Connect to" });
  await user.click(within(dialog).getByRole("button", { name: new RegExp(`^${name}`) }));
  await waitFor(() => expect(reload).toHaveBeenCalled());
  reload.mockReset();
  expect(location.hash).toBe("#/");
  return reloadApp(options);
}

async function go(topic: string) {
  location.hash = `#/topic/${topic}`;
  window.dispatchEvent(new Event("hashchange"));
  return screen.findByRole("textbox", { name: "Message" });
}

test("says which server it is on, and keeps each one's draft for it", async () => {
  let { user } = await open();
  expect(document.querySelector(".server-line")).toHaveTextContent("127.0.0.1");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Half a thought");
  ({ user } = await choose(user, "localhost"));
  expect(document.querySelector(".server-line")).toHaveTextContent("localhost");
  expect(await go("t4")).not.toHaveTextContent("Half a thought");
  await choose(user, "127.0.0.1");
  expect(await go("t4")).toHaveTextContent("Half a thought");
}, 60_000);

test("a message not confirmed goes to its own server alone, under the same id, once that is chosen again", async () => {
  let { user } = await open();
  // Its server has not answered when the other is chosen.
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "On its way{Enter}");
  const unread = async (): Promise<string[]> => JSON.parse(await mock("/link")).unread;
  await waitFor(async () => expect(await unread()).toHaveLength(1));
  const [id] = await unread();
  ({ user } = await choose(user, "localhost"));
  await mock("/link?clear");
  await go("t4");
  expect(mine("On its way")).toHaveLength(0);
  expect(await heard()).toEqual([]);
  await choose(user, "127.0.0.1");
  await go("t4");
  await waitFor(() => expect(mine("On its way")[0]?.querySelector(".receipt")).toBeTruthy());
  expect(mine("On its way")).toHaveLength(1);
  expect(await heard()).toEqual([id]);
}, 60_000);

test("a message held for more than a day waits for the owner, as its server no longer knows the id", async () => {
  let { user } = await open();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Days ago{Enter}");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  ({ user } = await choose(user, "localhost"));
  await mock("/link?clear");
  await older(24);
  await choose(user, "127.0.0.1");
  await go("t4");
  await waitFor(() => expect(mine("Days ago")[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"));
  expect(await heard()).toEqual([]);
}, 60_000);

test("the day counts from when a message first went, not from when its server is left", async () => {
  let { user, store } = await open();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Sent early{Enter}");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  const [id] = JSON.parse(await mock("/link")).unread;
  // The page stayed open, its server silent, for most of the day.
  const first = store.firstSent.get(id)!;
  expect((await kept())[id].at).toBe(first.at);
  first.at! -= 24 * 60 * 60 * 1000;
  ({ user } = await choose(user, "localhost"));
  expect((await kept())[id].at).toBe(first.at);
  await mock("/link?clear");
  await choose(user, "127.0.0.1");
  await go("t4");
  await waitFor(() => expect(mine("Sent early")[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"));
  expect(await heard()).toEqual([]);
}, 60_000);

test("on a page left open for more than a day, a message waits for the owner as the link comes back", async () => {
  const { user, store } = await open();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Overnight{Enter}");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  const [id] = JSON.parse(await mock("/link")).unread;
  const first = store.firstSent.get(id)!;
  expect(store.mayRepeat(id)).toBe(true);
  // A clock that was two days ahead, since set right.
  first.at! += 48 * 60 * 60 * 1000;
  expect(store.mayRepeat(id)).toBe(false);
  first.at! -= 72 * 60 * 60 * 1000;
  await mock("/link?clear");
  store.session!.reconnect();
  await waitFor(() => expect(mine("Overnight")[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"), { timeout: 10_000 });
  await online();
  expect(await heard()).toEqual([]);
  // The owner may still send it; the time it first went stays until it is answered.
  await user.click(mine("Overnight")[0].querySelector<HTMLElement>(".failed-mark")!);
  const ask = screen.queryByRole("dialog", { name: "Send this again?" });
  if (ask) await user.click(within(ask).getByRole("button", { name: "Send again" }));
  await waitFor(async () => expect(await heard()).toEqual([id]));
  await waitFor(async () => expect(await kept()).toEqual({}));
}, 60_000);

test("a message sent before its server was paired with again waits for the owner, as another device's", async () => {
  let { user } = await open("#/topic/t4", [{ ...SERVERS[0], device: "first" }, SERVERS[1]]);
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Before pairing{Enter}");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  ({ user } = await choose(user, "localhost"));
  await mock("/link?clear");
  const { credentials } = await import("../model/servers");
  credentials.save({ server: SERVERS[0].server, token: "mock-token", device: "second" });
  sessionStorage.setItem("server", "one");
  await reloadApp();
  await go("t4");
  await waitFor(() => expect(mine("Before pairing")[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"));
  expect(await heard()).toEqual([]);
}, 60_000);

test("a tab whose pairing another tab ended loads again and saves nothing more", async () => {
  const { store } = await open();
  localStorage.setItem("vendetta.servers", JSON.stringify([SERVERS[1]]));
  window.dispatchEvent(new StorageEvent("storage", { key: "vendetta.servers" }));
  expect(reload).toHaveBeenCalledOnce();
  const { persistence } = await import("../model/storage");
  const save = vi.spyOn(persistence, "save");
  store.flush();
  expect(save).not.toHaveBeenCalled();
}, 60_000);

test("a message held since before stays as old as it is when its server is left again", async () => {
  let { user } = await open();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Still waiting{Enter}");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  const [id] = JSON.parse(await mock("/link")).unread;
  ({ user } = await choose(user, "localhost"));
  await older(20);
  const { at } = (await kept())[id];
  // Its server is silent this time too.
  ({ user } = await choose(user, "127.0.0.1"));
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toContain(id));
  await choose(user, "localhost");
  expect((await kept())[id].at).toBe(at);
  await mock("/link?clear");
}, 60_000);

test("a failed message keeps its Send again, its file and its id", async () => {
  let { user } = await open("#/topic/t5");
  await mock("/drop?request=send&times=2");
  const files = document.querySelector<HTMLInputElement>("input[type=file][multiple]:not([accept])")!;
  await user.upload(files, new File(["the plan"], "plan.txt", { type: "text/plain" }));
  await waitFor(() => expect(all(".tray__item")[0]).toHaveTextContent("plan.txt"));
  await user.click(screen.getByRole("button", { name: "Send" }));
  const failed = () => all(".message--owner").at(-1)?.querySelector<HTMLElement>(".failed-mark");
  await waitFor(() => expect(failed()).toHaveTextContent("Not confirmed"), { timeout: 15_000 });
  await online();
  const [id] = await heard();
  ({ user } = await choose(user, "localhost"));
  ({ user } = await choose(user, "127.0.0.1"));
  await go("t5");
  await waitFor(() => expect(failed()).toHaveTextContent("Not confirmed"));
  await user.click(failed()!);
  const ask = screen.queryByRole("dialog", { name: "Send this again?" });
  if (ask) await user.click(within(ask).getByRole("button", { name: "Send again" }));
  await waitFor(() => expect(failed()).toBeFalsy(), { timeout: 15_000 });
  expect(all(".message--owner").at(-1)).toHaveTextContent("plan.txt");
  expect(new Set(await heard())).toEqual(new Set([id]));
}, 60_000);

test("an upload goes on from what its server holds once that is chosen again", async () => {
  const clip = readFileSync("mock/fixtures/clip.mp4");
  const log = async (query = "") => JSON.parse(await mock(`/uploads${query}`)) as { starts: { upload: string }[]; chunks: { upload: string; offset: number }[] };
  let { user } = await open("#/topic/t5", SERVERS, { delays: { upload_chunk: 200 }, before: () => log("?chunk=8192") });
  await user.upload(document.querySelector<HTMLInputElement>("input[type=file][accept='image/*,video/*']:not([capture])")!, new File([clip], "clip.mp4", { type: "video/mp4" }));
  await waitFor(() => expect(all(".tray__item")[0]).toHaveTextContent("clip.mp4"));
  await user.click(screen.getByRole("button", { name: "Send" }));
  await waitFor(async () => expect((await log()).chunks.length).toBeGreaterThan(2));
  ({ user } = await choose(user, "localhost"));
  await choose(user, "127.0.0.1");
  await go("t5");
  await waitFor(() => expect(all('.video-tile[data-blob^="m-"]', all(".message--owner").at(-1)!)).toHaveLength(1), { timeout: 20_000 });
  const { starts, chunks } = await log();
  expect(new Set(starts.map((start) => start.upload)).size).toBe(1);
  expect(chunks.filter((chunk) => chunk.offset === 0)).toHaveLength(1);
}, 60_000);

test("a server that can't be reached is said, with the others to choose, and never left by itself", async () => {
  let { user } = await open("#/", [...SERVERS, OFF]);
  // Its own address says nothing of it: the third is named by its host too.
  localStorage.setItem("vendetta.off.endpoints", JSON.stringify(JSON.stringify({ coordinator: OFF.server, listed: [{ id: "w", name: "attic", state: "linked" }], paired_worker: "w" })));
  ({ user } = await choose(user, "attic", { link: false }));
  const banner = await screen.findByRole("button", { name: /Can't reach attic · choose another/ });
  expect(document.querySelector(".server-line")).toHaveTextContent("attic");
  await user.click(banner);
  const dialog = await screen.findByRole("dialog", { name: "Connect to" });
  expect(within(dialog).getByRole("button", { name: /^attic/ })).toHaveTextContent("can't be reached");
  await user.click(within(dialog).getByRole("button", { name: /^localhost/ }));
  await waitFor(() => expect(reload).toHaveBeenCalled());
  await reloadApp();
  expect(document.querySelector(".server-line")).toHaveTextContent("localhost");
}, 60_000);

test("pairs with one more, and goes back from it with nothing lost", async () => {
  const { user } = await open();
  await user.click(document.querySelector<HTMLElement>(".server-line")!);
  await user.click(await screen.findByRole("button", { name: "Pair another" }));
  await waitFor(() => expect(reload).toHaveBeenCalled());
  await reloadApp({ link: false });
  expect(await screen.findByRole("heading", { name: "Pair with Vendetta" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Back to 127.0.0.1" }));
  await reloadApp();
  expect(document.querySelector(".server-line")).toHaveTextContent("127.0.0.1");
}, 60_000);

test("a page that can't keep what is unsent stays where it is and says so", async () => {
  const { user, store } = await open();
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Too much to keep");
  const { refuse } = await import("../model/local");
  refuse("draft t4");
  await store.moveTo((await import("../model/servers")).places()[1]);
  expect(reload).not.toHaveBeenCalled();
  expect(await screen.findByText(/no room to keep what you haven't sent/)).toBeInTheDocument();
}, 60_000);

test("what waits survives another tab still on that server, whose copy of the chats lacks it", async () => {
  let { user } = await open("#/topic/t5");
  await mock("/drop?request=send&times=2");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Failed here{Enter}");
  await waitFor(() => expect(mine("Failed here")[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"), { timeout: 15_000 });
  await online();
  const failedIds = await heard();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "On its way{Enter}");
  const unread = async (): Promise<string[]> => JSON.parse(await mock("/link")).unread;
  await waitFor(async () => expect((await unread()).length).toBeGreaterThan(0));
  const [id] = await unread();
  ({ user } = await choose(user, "localhost"));
  await mock("/link?clear");
  const chats = (await keys<string>(state())).filter((key) => key.startsWith("chat:"));
  await delMany(chats, state());
  await choose(user, "127.0.0.1");
  await go("t5");
  await waitFor(() => expect(within(mine("On its way")[0]).getByLabelText("Delivered")).toBeInTheDocument());
  expect(mine("On its way")).toHaveLength(1);
  expect((await heard()).filter((sent) => sent === id)).toHaveLength(1);
  expect(mine("Failed here")).toHaveLength(1);
  expect(failedIds).not.toContain(id);
  expect(mine("Failed here")[0].querySelector(".failed-mark")).toHaveTextContent("Not confirmed");
  // The failed one's record stays as long as the message does.
  await waitFor(async () => expect(Object.values(await kept()).map((held) => held.message?.text)).toEqual(["Failed here"]));
}, 60_000);

/** Another tab still on the first server saves its copy of the chats, which lacks what is unsent here. */
const overwritten = async () => delMany((await keys<string>(state())).filter((key) => key.startsWith("chat:")), state());
const notConfirmed = (text: string) => waitFor(() => expect(mine(text)[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"), { timeout: 15_000 });

test("a message not confirmed stays through a reload when another tab saved its copy of the chat", async () => {
  const { user } = await open();
  await mock("/drop?request=send&times=2");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Never answered{Enter}");
  await notConfirmed("Never answered");
  await online();
  const sent = await heard();
  await overwritten();
  await reloadApp();
  await notConfirmed("Never answered");
  expect(mine("Never answered")).toHaveLength(1);
  // The owner's to send again: it doesn't go by itself.
  expect(await heard()).toEqual(sent);
}, 60_000);

test("one still on its way as the tab closed waits for the owner too", async () => {
  const { user } = await open();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Cut short{Enter}");
  await waitFor(async () => expect(Object.values(await kept()).map((held) => held.message?.text)).toEqual(["Cut short"]));
  await overwritten();
  await mock("/link?clear");
  await reloadApp();
  await notConfirmed("Cut short");
  expect(await heard()).toEqual([]);
}, 60_000);

test("one held that failed after it went again waits for the owner, whatever another tab saves", async () => {
  let { user } = await open();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Failed on return{Enter}");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  ({ user } = await choose(user, "localhost"));
  await mock("/link?clear");
  await mock("/drop?request=send&times=2");
  await choose(user, "127.0.0.1");
  await go("t4");
  await notConfirmed("Failed on return");
  await online();
  const sent = await heard();
  expect(sent.length).toBeGreaterThan(0);
  await overwritten();
  await reloadApp();
  await notConfirmed("Failed on return");
  expect(await heard()).toEqual(sent);
}, 60_000);

test("a held message names its agents again as it goes", async () => {
  let { user, store } = await open();
  await mock("/link?deaf");
  const mentions = [{ kind: "agent" as const, id: "t1" }];
  store.send("Ask @Builder", "t4", undefined, [], mentions);
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  ({ user } = await choose(user, "localhost"));
  await mock("/link?clear");
  await choose(user, "127.0.0.1");
  await waitFor(async () => expect(await heard()).toHaveLength(1));
  expect(sentFrames(["send"]).at(-1)).toMatchObject({ text: "Ask @Builder", mentions });
}, 60_000);

test("a message stopped by a move the browser had no room for goes after all", async () => {
  const { store } = await open();
  vi.spyOn(store, "leave").mockImplementation(async () => {
    store.send("Written meanwhile", "t4");
    await waitFor(() => expect(store.held.size).toBe(1));
    return false;
  });
  await store.moveTo((await import("../model/servers")).places()[1]);
  expect(reload).not.toHaveBeenCalled();
  await waitFor(async () => expect(await heard()).toHaveLength(1));
  await waitFor(() => expect(mine("Written meanwhile")[0]?.querySelector(".receipt")).toBeTruthy());
  expect(mine("Written meanwhile")).toHaveLength(1);
}, 60_000);

test("nor does one stay on its way whose link check ended during such a move", async () => {
  const { store } = await open();
  let checked = (_: "notSent") => {};
  const check = vi.spyOn(store.session!, "sendChecked").mockReturnValueOnce(new Promise((resolve) => (checked = resolve)));
  store.send("Checked meanwhile", "t4");
  await waitFor(() => expect(check).toHaveBeenCalled());
  vi.spyOn(store, "leave").mockImplementation(async () => {
    checked("notSent");
    await waitFor(() => expect(store.held.size).toBe(1));
    return false;
  });
  await store.moveTo((await import("../model/servers")).places()[1]);
  await waitFor(async () => expect(await heard()).toHaveLength(1));
  await waitFor(() => expect(mine("Checked meanwhile")[0]?.querySelector(".receipt")).toBeTruthy());
}, 60_000);

test("a deleted chat takes its failed messages' records with it, deleted while the link was down too", async () => {
  const { user, store } = await open();
  const fails = async (topic: string, text: string) => {
    await go(topic);
    await mock("/fail?request=send&message=No%20such%20agent");
    await user.type(screen.getByRole("textbox", { name: "Message" }), `${text}{Enter}`);
    await waitFor(() => expect(mine(text)[0]?.querySelector(".failed-mark")).toBeTruthy());
  };
  const texts = async () => Object.values(await kept()).map((held) => held.message?.text).sort();
  await fails("t4", "In the first");
  await fails("t5", "In the second");
  await waitFor(async () => expect(await texts()).toEqual(["In the first", "In the second"]));
  await mock("/forget?topic=t4");
  await waitFor(async () => expect(await texts()).toEqual(["In the second"]));
  // Its snapshot after a while away lacks the chat.
  store.session!.stop();
  await mock("/forget?topic=t5");
  store.session!.start();
  store.session!.resync();
  await waitFor(async () => expect(await texts()).toEqual([]));
}, 60_000);

test("a worker that stands in and lacks the chat takes no failed message's record", async () => {
  const { user, store } = await open();
  await go("t5");
  await mock("/fail?request=send&message=No%20such%20agent");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Not lost{Enter}");
  await waitFor(() => expect(mine("Not lost")[0]?.querySelector(".failed-mark")).toBeTruthy());
  await waitFor(async () => expect(Object.keys(await kept())).toHaveLength(1));
  const snapshot = { type: "snapshot", epoch: store.state.epoch, seq: store.state.seq, topics: [], messages: {} };
  store.direct = { id: "w1", name: "desk", url: "ws://desk", state: "linked" };
  store.handle(snapshot);
  expect(store.state.topics.t5).toBeUndefined();
  expect(store.firstSent.size).toBe(1);
  expect(Object.values(await kept()).map((held) => held.message?.text)).toEqual(["Not lost"]);
}, 60_000);

test("a message discarded in one tab goes from another that still shows it", async () => {
  const { user, store } = await open();
  await mock("/fail?request=send&message=No%20such%20agent");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Never mind{Enter}");
  await waitFor(() => expect(mine("Never mind")[0]?.querySelector(".failed-mark")).toBeTruthy());
  const [[id]] = Object.entries(await kept());
  const other = new BroadcastChannel("vendetta-discards.one");
  other.postMessage(id);
  await waitFor(() => expect(mine("Never mind")).toHaveLength(0));
  await waitFor(async () => expect(await kept()).toEqual({}));
  // And says so of its own.
  await mock("/fail?request=send&message=No%20such%20agent");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Nor this{Enter}");
  await waitFor(() => expect(mine("Nor this")[0]?.querySelector(".failed-mark")).toBeTruthy());
  const told = new Promise((heard) => (other.onmessage = (event) => heard(event.data)));
  const message = store.state.messages.t4.find((m) => m.text === "Nor this")!;
  store.discard(message);
  expect(await told).toBe(message.clientId);
  other.close();
}, 60_000);

test("a notification of another server shows its chat there, says so, and leaves the owner's choice", async () => {
  const { store } = await open("#/topic/t4", SERVERS, {});
  localStorage.setItem("vendetta.webPush", '"two"');
  localStorage.setItem("vendetta.server", '"one"');
  store.openPush({ topic: "t5" });
  await waitFor(() => expect(reload).toHaveBeenCalled());
  expect(location.hash).toBe("#/push/t5");
  await reloadApp();
  expect(document.querySelector(".server-line")).toHaveTextContent("localhost");
  expect(await screen.findByText("Now on localhost, where the notification came from")).toBeInTheDocument();
  await waitFor(() => expect(location.hash).toBe("#/topic/t5"));
  expect(localStorage.getItem("vendetta.server")).toBe('"one"');
}, 60_000);

/** The browser's push service: one subscription, and what the page was asked by the service worker. */
function pushService() {
  let key: ArrayBuffer | undefined;
  const subscription = () => key && { endpoint: "https://push.example/1", options: { applicationServerKey: key }, toJSON: () => ({ endpoint: "https://push.example/1", keys: { p256dh: "p", auth: "a" } }), unsubscribe: async () => !(key = undefined) };
  const registration = { active: { scriptURL: new URL("./sw.js?keep", location.href).href }, pushManager: { getSubscription: async () => subscription() ?? null, subscribe: async (options: { applicationServerKey: Uint8Array<ArrayBuffer> }) => ((key = options.applicationServerKey.buffer), subscription()) }, getNotifications: async () => [] };
  vi.stubGlobal("PushManager", class {});
  vi.stubGlobal("Notification", Object.assign(class {}, { permission: "granted" }));
  Object.defineProperty(navigator, "serviceWorker", { configurable: true, value: { getRegistration: async () => registration, addEventListener() {}, ready: Promise.resolve(registration) } });
}
afterEach(() => {
  vi.unstubAllGlobals();
  Reflect.deleteProperty(navigator, "serviceWorker");
});

test("on a coordinator's computer, pushes come from the coordinator, which is told over a connection of its own", async () => {
  pushService();
  const hub = JSON.stringify({ coordinator: SERVERS[0].server, listed: [{ id: "w", name: "attic", url: SERVERS[1].server, state: "linked" }] });
  await mock("/web-push?clear");
  let { user, store } = await open("#/settings", [SERVERS[0]], { prefs: { "one.endpoints": JSON.stringify(hub) } });
  ({ user, store } = await choose(user, "attic"));
  // Another connection to it takes nothing of this page's.
  const { state: before } = store;
  await store.enablePush();
  const told = async () => (JSON.parse(await mock("/web-push")) as { type: string }[]).map((frame) => frame.type);
  expect(await told()).toEqual(["web_push_subscribe"]);
  expect(store.state.epoch).toBe(before.epoch);
  expect(localStorage.getItem("vendetta.webPush")).toBe('"one"');
  expect(JSON.parse(localStorage.getItem("vendetta.pushTold")!)).toMatchObject({ server: "one", endpoint: "https://push.example/1" });
  location.hash = "#/settings";
  window.dispatchEvent(new Event("hashchange"));
  expect(await screen.findByText(/They come from Coordinator, whichever of its computers this page is on/)).toBeInTheDocument();
  // Known already, it is not told again before a day is over.
  await store.syncPush();
  expect(await told()).toHaveLength(1);
  localStorage.setItem("vendetta.pushTold", JSON.stringify({ server: "one", endpoint: "https://push.example/1", at: Date.now() - 25 * 60 * 60 * 1000 }));
  await store.syncPush();
  expect(await told()).toEqual(["web_push_subscribe", "web_push_subscribe"]);
  // Here it shows only what this computer itself hears of.
  expect(store.showsPush({ topic: "t4" })).toBe(false);
  await store.disablePush();
  await waitFor(async () => expect((await told()).at(-1)).toBe("web_push_unsubscribe"));
}, 60_000);
