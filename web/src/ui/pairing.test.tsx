// A pairing link on the page at an address of its own: any server can stand in it, so the page
// names that server and pairs only once Pair is pressed.
import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";

const CODE = "ABCDEFGHJKLMNPQRSTUV";
const LINK = `vendetta://pair?url=${encodeURIComponent("wss://other.example/v1")}&code=${CODE}`;

/** The pairing screen of a page loaded with LINK, and what it pairs with. */
async function open(apart: boolean) {
  for (const { name } of [...document.documentElement.attributes]) document.documentElement.removeAttribute(name);
  if (apart) document.documentElement.dataset.apart = "";
  history.replaceState(null, "", `/?pair=${encodeURIComponent(LINK)}`);
  vi.resetModules();
  const [{ Pairing }, { store }] = await Promise.all([import("./Settings"), import("../model/store")]);
  const paired = vi.spyOn(store, "pair").mockImplementation(() => {});
  render(<Pairing />);
  return { paired };
}

beforeEach(() => localStorage.clear());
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

it("a page its server serves pairs at once", async () => {
  const { paired } = await open(false);
  await waitFor(() => expect(paired).toHaveBeenCalledExactlyOnceWith("wss://other.example/v1", CODE, expect.any(String)));
  expect(document.querySelector(".pairing__with")).toBeNull();
});

it("unpairing ends the browser's pushes before the page reloads", async () => {
  await open(true);
  const [{ store }, push] = await Promise.all([import("../model/store"), import("../model/push")]);
  let ended = () => {};
  vi.spyOn(push, "unsubscribe").mockReturnValue(new Promise((resolve) => (ended = resolve)));
  const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
  store.pushEnabled = true;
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
