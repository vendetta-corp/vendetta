// A page at an address of its own, paired with several servers: which one it is on, choosing another,
// and what is unsent waiting for its own. Both servers here are the file's mock, under two names.
import { readFileSync } from "node:fs";
import { beforeEach, expect, test, vi } from "vitest";
import { MOCK, all, mock, online, openApp, reloadApp, screen, waitFor, within } from "../test/app";

const at = (host: string) => MOCK.replace(/^http:\/\/[^:]+/, `ws://${host}`) + "/v1";
const SERVERS = [
  { key: "one", server: at("127.0.0.1"), token: "mock-token" },
  { key: "two", server: at("localhost"), token: "mock-token" },
];
const OFF = { key: "off", server: "ws://127.0.0.1:9/v1", token: "mock-token" };

type User = Awaited<ReturnType<typeof openApp>>["user"];
const mine = (text: string) => all(".message--owner").filter((el) => el.textContent?.includes(text));
const heard = async (): Promise<string[]> => JSON.parse(await mock("/link")).heard;
const reload = vi.fn();

beforeEach(() => {
  reload.mockReset();
  Object.defineProperty(location, "reload", { configurable: true, value: reload });
});

const open = (route = "#/topic/t4", servers: object[] = SERVERS, options: Parameters<typeof openApp>[1] = {}) => openApp(route, { apart: true, ...options, prefs: { servers: JSON.stringify(servers), server: '"one"' } });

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
  const held = JSON.parse(localStorage.getItem("vendetta.one.held")!);
  localStorage.setItem("vendetta.one.held", JSON.stringify({ ...held, at: held.at - 24 * 60 * 60 * 1000 }));
  await choose(user, "127.0.0.1");
  await go("t4");
  await waitFor(() => expect(mine("Days ago")[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"));
  expect(await heard()).toEqual([]);
}, 60_000);

test("a message held since before stays as old as it is when its server is left again", async () => {
  const { user, store } = await open();
  await mock("/link?deaf");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Still waiting{Enter}");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  const held = () => JSON.parse(localStorage.getItem("vendetta.one.held")!);
  await store.leave();
  const at = held().at - 20 * 60 * 60 * 1000;
  localStorage.setItem("vendetta.one.held", JSON.stringify({ ...held(), at }));
  await store.leave();
  expect(held().at).toBe(at);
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
