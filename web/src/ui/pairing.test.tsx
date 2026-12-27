// A pairing link on the page at an address of its own: any server can stand in it, so the page
// names that server and pairs only once Pair is pressed.
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const CODE = "ABCDEFGHJKLMNPQRSTUV";
const LINK = `vendetta://pair?url=${encodeURIComponent("wss://other.example/v1")}&code=${CODE}`;

/** The pairing screen of a page loaded with LINK, and what it pairs with. */
async function open(apart: boolean, link = LINK, hash = "") {
  for (const { name } of [...document.documentElement.attributes]) document.documentElement.removeAttribute(name);
  if (apart) document.documentElement.dataset.apart = "";
  history.replaceState(null, "", (link ? `/?pair=${encodeURIComponent(link)}` : "/") + hash);
  for (const meta of document.head.querySelectorAll("meta[http-equiv]")) meta.remove();
  vi.resetModules();
  // As `main.tsx` does.
  const [{ narrow }, { reach }] = await Promise.all([import("../model/apart"), import("../model/servers")]);
  const servers = reach();
  if (servers) narrow(servers);
  const [{ Pairing }, { store }] = await Promise.all([import("./Settings"), import("../model/store")]);
  const paired = vi.spyOn(store, "pair").mockReturnValue(true);
  render(<Pairing />);
  return { paired };
}

beforeEach(() => (localStorage.clear(), sessionStorage.clear()));
afterEach(() => {
  cleanup();
  document.documentElement.removeAttribute("data-apart");
});

it("a page at its own address names the link's server and waits for Pair", async () => {
  const { paired } = await open(true);
  await waitFor(() => expect(document.querySelector(".pairing__with")?.textContent).toBe("Pair connects this browser to other.example."));
  expect(paired).not.toHaveBeenCalled();
  // A reload neither shows nor spends the code again.
  expect(location.search).toBe("");
  await userEvent.click(screen.getByRole("button", { name: "Pair" }));
  expect(paired).toHaveBeenCalledExactlyOnceWith("wss://other.example/v1", CODE, expect.any(String));
});

it("it names the server of a whole link typed in the code field, whatever the Server field says", async () => {
  await open(true);
  await userEvent.clear(screen.getByLabelText("Pairing code or link"));
  await userEvent.click(screen.getByLabelText("Pairing code or link"));
  await userEvent.paste(LINK.replace("other.example", "third.example"));
  expect(document.querySelector(".pairing__with")?.textContent).toContain("third.example");
});

it("a link of the web app says which server it is about, and waits for Pair", async () => {
  const { paired } = await open(true, "", `#/at/other.example/pair/${CODE}`);
  expect(await screen.findByText(/The link you opened is about/)).toHaveTextContent("about other.example, and this browser isn't paired with it yet");
  expect(location.href).not.toContain(CODE);
  expect(paired).not.toHaveBeenCalled();
  await userEvent.click(screen.getByRole("button", { name: "Pair" }));
  expect(paired).toHaveBeenCalledExactlyOnceWith("wss://other.example/v1", CODE, expect.any(String));
});

it("a link to a page names its server, for which the code alone is asked", async () => {
  const { paired } = await open(true, "", "#/at/other.example/view/plan");
  await userEvent.type(await screen.findByLabelText("Pairing code or link"), CODE);
  await userEvent.click(screen.getByRole("button", { name: "Pair" }));
  expect(paired).toHaveBeenCalledExactlyOnceWith("wss://other.example/v1", CODE, expect.any(String));
  // Kept, to be opened once paired.
  expect(location.hash).toBe("#/at/other.example/view/plan");
});

it("a page its server serves pairs at once", async () => {
  const { paired } = await open(false);
  await waitFor(() => expect(paired).toHaveBeenCalledExactlyOnceWith("wss://other.example/v1", CODE, expect.any(String)));
  expect(document.querySelector(".pairing__with")).toBeNull();
});

it("a page that holds tokens loads again to reach one more server, and pairs with it then", async () => {
  localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "one", server: "wss://hub.example/v1", token: "t" }]));
  sessionStorage.setItem("server", "new");
  const policies = () => [...document.head.querySelectorAll('meta[http-equiv="Content-Security-Policy"]')].map((meta) => meta.getAttribute("content"));
  const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
  let { paired } = await open(true);
  expect(policies().join()).toContain("wss://hub.example");
  expect(policies().join()).not.toContain("other.example");
  await userEvent.click(await screen.findByRole("button", { name: "Pair" }));
  expect(reload).toHaveBeenCalledOnce();
  expect(paired).not.toHaveBeenCalled();
  cleanup();
  ({ paired } = await open(true, ""));
  expect(policies().join()).toContain("wss://other.example");
  expect(paired).toHaveBeenCalledExactlyOnceWith("wss://other.example/v1", CODE, expect.any(String));
  // The code is spent once.
  cleanup();
  ({ paired } = await open(true, ""));
  expect(policies().join()).not.toContain("other.example");
  expect(paired).not.toHaveBeenCalled();
  reload.mockRestore();
});

it("a browser with no room for a pairing says so before the code is spent", async () => {
  await open(true);
  const { store } = await import("../model/store");
  vi.mocked(store.pair).mockRestore();
  const connect = vi.spyOn(store, "connect").mockImplementation(() => {});
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => { throw new DOMException("full", "QuotaExceededError"); } });
  await userEvent.click(screen.getByRole("button", { name: "Pair" }));
  expect(await screen.findByRole("alert")).toHaveTextContent("no room to keep a pairing");
  expect(connect).not.toHaveBeenCalled();
  vi.unstubAllGlobals();
  await userEvent.click(screen.getByRole("button", { name: "Pair" }));
  expect(connect).toHaveBeenCalledOnce();
});

it("unpairing leaves the pushes another tab gave to another server since", async () => {
  localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "one", server: "wss://hub.example/v1", token: "t" }, { key: "two", server: "wss://attic.example/v1", token: "t" }]));
  sessionStorage.setItem("server", "one");
  localStorage.setItem("vendetta.webPush", '"one"');
  await open(true);
  const [{ store }, push] = await Promise.all([import("../model/store"), import("../model/push")]);
  expect(store.pushEnabled).toBe(true);
  localStorage.setItem("vendetta.webPush", '"two"');
  const unsubscribe = vi.spyOn(push, "unsubscribe").mockResolvedValue(undefined);
  const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
  await store.unpair();
  expect(unsubscribe).not.toHaveBeenCalled();
  expect(localStorage.getItem("vendetta.webPush")).toBe('"two"');
  reload.mockRestore();
});

it("unpairing ends the browser's pushes, turned on in another tab since, before the page reloads", async () => {
  localStorage.setItem("vendetta.servers", JSON.stringify([{ key: "one", server: "wss://hub.example/v1", token: "t" }]));
  await open(true);
  const [{ store }, push] = await Promise.all([import("../model/store"), import("../model/push")]);
  let ended = () => {};
  vi.spyOn(push, "unsubscribe").mockReturnValue(new Promise((resolve) => (ended = resolve)));
  const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
  expect(store.pushEnabled).toBe(false);
  localStorage.setItem("vendetta.webPush", '"one"');
  location.hash = "#/settings";
  const unpaired = store.unpair();
  // The last thing it does before it reloads.
  await waitFor(() => expect(location.hash).toBe("#/"));
  expect(reload).not.toHaveBeenCalled();
  ended();
  await unpaired;
  expect(reload).toHaveBeenCalledOnce();
  reload.mockRestore();
});
