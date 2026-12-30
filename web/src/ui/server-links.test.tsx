// Links that say which server they are about (`#/at/HOST/ROUTE`), on the web app paired with two:
// both are the file's mock, under two names.
import { act } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import { MOCK, all, mock, openApp, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

const PORT = new URL(MOCK).port;
const ONE = `127.0.0.1:${PORT}`;
const TWO = `localhost:${PORT}`;
const CODE = "ABCDEFGHJKLMNPQRSTUV";
const PAGE = "2026-10-31-training-log";
const SERVERS = [
  { key: "one", server: `ws://${ONE}/v1`, token: "mock-token" },
  { key: "two", server: `ws://${TWO}/v1`, token: "mock-token" },
];

const reload = vi.fn();
beforeEach(() => {
  reload.mockReset();
  Object.defineProperty(location, "reload", { configurable: true, value: reload });
});

const open = (route: string) => openApp(route, { prefs: { servers: JSON.stringify(SERVERS), server: '"one"' } });
const line = () => document.querySelector(".server-line");
const chosen = () => localStorage.getItem("vendetta.server");

/** Follows a link in the open page, as a click on it does. */
function follow(hash: string) {
  act(() => {
    location.hash = hash;
    window.dispatchEvent(new Event("hashchange"));
  });
}

test("a link opens on the server it is about, and the owner's choice stays", async () => {
  await open(`#/at/${TWO}/topic/t4`);
  expect(line()).toHaveTextContent("localhost");
  expect(location.hash).toBe("#/topic/t4");
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("Now on localhost, where the link leads"));
  expect(chosen()).toBe('"one"');
}, 60_000);

test("followed in an open page, it takes the tab there and what is unsent waits", async () => {
  const { user } = await open("#/topic/t4");
  await user.type(screen.getByRole("textbox", { name: "Message" }), "Half a thought");
  follow(`#/at/${TWO}/topic/t4`);
  await waitFor(() => expect(reload).toHaveBeenCalledOnce());
  await reloadApp();
  expect(line()).toHaveTextContent("localhost");
  expect(screen.getByRole("textbox", { name: "Message" })).not.toHaveTextContent("Half a thought");
  expect(chosen()).toBe('"one"');
  reload.mockReset();
  follow(`#/at/${ONE}/topic/t4`);
  await waitFor(() => expect(reload).toHaveBeenCalledOnce());
  await reloadApp();
  expect(screen.getByRole("textbox", { name: "Message" })).toHaveTextContent("Half a thought");
}, 60_000);

test("about this server, it opens in place", async () => {
  await open("#/topic/t4");
  follow(`#/at/${ONE}/topic/t1`);
  await waitFor(() => expect(location.hash).toBe("#/topic/t1"));
  expect(reload).not.toHaveBeenCalled();
}, 60_000);

test("a broken link says so and leaves the page as it was", async () => {
  const said = () => waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("This link is broken"));
  await open(`#/at/${TWO}/view/%ZZ`);
  await said();
  expect([location.hash, line()?.textContent]).toEqual(["#/", "127.0.0.1"]);
  follow("#/topic/t4");
  for (const hash of ["#/view/%ZZ", "#/voice/%ZZ", "#/push/%ZZ", `#/at/${ONE}/view/%C3`]) {
    follow(hash);
    await said();
    expect(location.hash).toBe("#/topic/t4");
  }
  expect(screen.getByRole("textbox", { name: "Message" })).toBeInTheDocument();
  expect(reload).not.toHaveBeenCalled();
}, 60_000);

test("a server not paired with is named, and pairs only once the owner says so", async () => {
  const { user } = await open(`#/at/other.example/pair/${CODE}`);
  let ask = await screen.findByRole("dialog", { name: "Not paired with this server" });
  expect(ask).toHaveTextContent("other.example");
  expect(location.href).not.toContain(CODE);
  expect(line()).toHaveTextContent("127.0.0.1");
  await user.click(within(ask).getByRole("button", { name: "Stay on 127.0.0.1" }));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect([location.hash, reload.mock.calls.length, sessionStorage.getItem("pairing")]).toEqual(["#/", 0, null]);
  follow(`#/at/other.example/pair/${CODE}`);
  ask = await screen.findByRole("dialog", { name: "Not paired with this server" });
  await user.click(within(ask).getByRole("button", { name: "Pair with it" }));
  await waitFor(() => expect(reload).toHaveBeenCalledOnce());
  expect([location.hash, sessionStorage.getItem("server")]).toEqual(["#/at/other.example/", "new"]);
  expect(JSON.parse(sessionStorage.getItem("pairing")!)).toEqual({ url: "wss://other.example/v1", code: CODE });
  expect(chosen()).toBe('"one"');
}, 60_000);

test("without a code, the pairing page keeps what the link opens", async () => {
  const { user } = await open(`#/at/other.example/view/${PAGE}`);
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Pair with it" }));
  await waitFor(() => expect(reload).toHaveBeenCalledOnce());
  expect(location.hash).toBe(`#/at/other.example/view/${PAGE}`);
  expect(sessionStorage.getItem("pairing")).toBeNull();
}, 60_000);

test("a pairing link of a server paired already says so, and may open it", async () => {
  const { user } = await open(`#/at/${TWO}/pair/${CODE}`);
  const ask = await screen.findByRole("dialog", { name: "Already paired with localhost" });
  expect(line()).toHaveTextContent("127.0.0.1");
  within(ask).getByRole("button", { name: "Pair again" });
  await user.click(within(ask).getByRole("button", { name: "Open localhost" }));
  await waitFor(() => expect(reload).toHaveBeenCalledOnce());
  expect([location.hash, sessionStorage.getItem("server"), chosen()]).toEqual(["#/", "two", '"one"']);
}, 60_000);

test("in a message, this server's links open in the page and another's in a tab of its own", async () => {
  const { user } = await open("#/topic/t4");
  const web = (host: string, route: string) => `${location.origin}/#/at/${host}/${route}`;
  await mock(`/say?topic=t4&text=${encodeURIComponent(`[Own](${web(ONE, `view/${PAGE}`)}) [Other](${web(TWO, `view/${PAGE}`)}) [Change](${web(ONE, "p/diff/change-ab12cd34")})`)}`);
  const link = async (name: string) => screen.findByRole("link", { name });
  // Not taken by the page: the browser opens it.
  const click = new Promise<boolean>((heard) => document.addEventListener("click", (event) => (heard(event.defaultPrevented), event.preventDefault()), { once: true }));
  await user.click(await link("Other"));
  expect(await click).toBe(false);
  expect(await link("Other")).toHaveAttribute("target", "_blank");
  await user.click(await link("Change"));
  await waitFor(() => expect(location.hash).toBe("#/p/diff/change-ab12cd34"));
  follow("#/topic/t4");
  const opened = () => sentFrames(["page"]).filter((frame) => frame.action === "open");
  expect(opened()).toHaveLength(0);
  await user.click(await link("Own"));
  await waitFor(() => expect(opened()).toHaveLength(1));
  expect(all(".toast--error")).toHaveLength(0);
}, 60_000);

test("a link at the address the server says is its own opens here, a stranger's never", async () => {
  const { user } = await open("#/topic/t4");
  const links = {
    Stranger: `${location.origin}/#/at/other.example/view/mac~${PAGE}`,
    Port: `${location.origin}/#/at/hub.example:8743/view/${PAGE}`,
    Said: `${location.origin}/#/at/hub.example/view/${PAGE}`,
  };
  await mock(`/say?topic=t4&text=${encodeURIComponent(Object.entries(links).map(([name, href]) => `[${name}](${href})`).join(" "))}`);
  const opened = () => sentFrames(["page"]).filter((frame) => frame.action === "open");
  // The message carries a page of the name a stranger's link has.
  await mock(`/say?topic=t4&page=plan&text=${encodeURIComponent(`[Namesake](${location.origin}/#/at/other.example/view/plan) [Carried](file:///home/me/pages/plan.html)`)}`);
  const carried = vi.fn();
  window.addEventListener("vendetta-open-page", carried);
  for (const name of ["Stranger", "Port", "Namesake"]) {
    const click = new Promise<boolean>((heard) => document.addEventListener("click", (event) => (heard(event.defaultPrevented), event.preventDefault()), { once: true }));
    await user.click(await screen.findByRole("link", { name }));
    expect(await click, name).toBe(false);
  }
  expect(opened()).toHaveLength(0);
  expect(carried).not.toHaveBeenCalled();
  await user.click(await screen.findByRole("link", { name: "Said" }));
  await waitFor(() => expect(opened()).toHaveLength(1));
  await user.click(await screen.findByRole("link", { name: "Carried" }));
  expect(carried).toHaveBeenCalledOnce();
  window.removeEventListener("vendetta-open-page", carried);
}, 60_000);

test("a page link opens the page from the chat it is in, and one that chat has no page for as any other link", async () => {
  const { user } = await open("#/topic/t4");
  const web = (route: string) => `${location.origin}/#/at/${ONE}/${route}`;
  const links = { Named: web(`view/${PAGE}/t1`), Mine: web("view/mine"), Other: web("view/mine/t1") };
  await mock(`/say?topic=t4&text=${encodeURIComponent(Object.entries(links).map(([name, href]) => `[${name}](${href})`).join(" "))}`);
  const tab = vi.spyOn(window, "open").mockReturnValue(null);
  const opened = () => sentFrames(["page"]).filter((frame) => frame.action === "open");
  // Whichever chat the link names, it opens from the one it is in.
  await user.click(await screen.findByRole("link", { name: "Named" }));
  await waitFor(() => expect(screen.getByRole("dialog", { name: "Training log" })).toBeInTheDocument());
  expect(opened().map((frame) => frame.args)).toEqual([{ page: PAGE, topic: "t4" }]);
  expect(location.hash).toBe("#/topic/t4");
  const { store } = await import("../model/store");
  act(() => store.closeLinkedPage());
  for (const [at, name] of (["Mine", "Other"] as const).entries()) {
    await user.click(await screen.findByRole("link", { name }));
    await waitFor(() => expect(tab).toHaveBeenCalledTimes(at + 1));
    expect(tab).toHaveBeenLastCalledWith(links[name], "_blank", "noopener,noreferrer");
  }
  expect(opened().slice(1).map((frame) => frame.args)).toEqual([{ page: "mine", topic: "t4" }, { page: "mine", topic: "t4" }]);
  expect(all(".toast--error")).toHaveLength(0);
  tab.mockRestore();
}, 60_000);
