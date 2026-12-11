// The chat switcher (Ctrl+K): projects listed and opened, the last visited first, and the chat
// list showing where the app is: the shown chat's project and team unfolded. Its row scrolled into view: e2e/switcher.spec.ts.
import { afterEach, expect, test } from "vitest";
import { type Opened, all, openApp, openRow, reloadApp, row, screen, waitFor, within } from "../test/app";

const titles = () => all(".switcher__title", screen.getByRole("dialog", { name: "Search" })).filter((el) => el.closest('[role="option"]')).map((el) => el.textContent);
const open = async (user: Opened["user"]) => {
  await user.keyboard("{Control>}k{/Control}");
  await screen.findByRole("dialog", { name: "Search" });
};
const absent = (title: string) => all(".sidebar .row").every((el) => !el.textContent?.includes(title));

test("nothing typed lists the chat visited before first and the one shown now second", async () => {
  const { user } = await openApp("#/topic/t5");
  await openRow(user, "Checkout copy");
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
  await open(user);
  await waitFor(() => expect(titles().slice(0, 2)).toEqual(["Product photos", "Checkout copy"]));
  // Enter goes back, and again comes here.
  await user.keyboard("{Enter}");
  await waitFor(() => expect(location.hash).toBe("#/topic/t5"));
  await open(user);
  await waitFor(() => expect(titles()[0]).toBe("Checkout copy"));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
  // Visits outlive a reload.
  const again = await reloadApp();
  await screen.findByRole("main", { name: "Checkout copy" });
  await open(again.user);
  await waitFor(() => expect(titles().slice(0, 2)).toEqual(["Product photos", "Checkout copy"]));
});

test("a project is listed, opens its page, and unfolds in the chat list", async () => {
  const { user } = await openApp("#/topic/t1", { prefs: { collapsedProjects: JSON.stringify(["g-shop"]) } });
  expect(absent("Checkout copy")).toBe(true);
  await open(user);
  await user.keyboard("acme-art");
  // The switcher's own: the inspector's model picker has options too, once it loads.
  const first = () => within(screen.getByRole("listbox", { name: "Chats, projects, and messages" })).getAllByRole("option")[0];
  await waitFor(() => expect(first()).toHaveTextContent("acme-art.shop"));
  expect(first()).toHaveTextContent("Project");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  await screen.findByRole("main", { name: "acme-art.shop" });
  await waitFor(() => expect(document.querySelector('.sidebar .project[data-project="acme-art.shop"] .project__toggle')).toHaveAttribute("aria-current", "page"));
  await waitFor(() => row("Checkout copy"));
  // Visited, it is listed first with nothing typed, after the one shown now.
  await open(user);
  await waitFor(() => expect(titles().slice(0, 2)).toEqual(["Web client parity", "acme-art.shop"]));
});

test("a chat opened inside a folded project and team is shown selected in the list, and back lands on the one before", async () => {
  const { user } = await openApp("#/topic/t4", { prefs: { collapsedProjects: JSON.stringify(["g-mux"]), foldedTeams: JSON.stringify(["t2"]), projectLimit: "1" } });
  expect(absent("Web client parity")).toBe(true);
  await open(user);
  await user.keyboard("web client");
  await waitFor(() => expect(titles()[0]).toBe("Web client parity"));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(location.hash).toBe("#/topic/t1"));
  await waitFor(() => expect(row("Web client parity")).toHaveClass("is-selected"));
  // Its project and team stay unfolded.
  expect([localStorage.getItem("vendetta.collapsedProjects"), localStorage.getItem("vendetta.foldedTeams")]).toEqual(["[]", "[]"]);
  history.back();
  await waitFor(() => expect(location.hash).toBe("#/topic/t4"));
  await waitFor(() => expect(row("Checkout copy")).toHaveClass("is-selected"));
});

test("the projects layout enters the shown chat's project", async () => {
  const { user } = await openApp("#/topic/t4", { prefs: { chatsLayout: JSON.stringify("projects") } });
  await waitFor(() => expect(row("Checkout copy")).toHaveClass("is-selected"));
  await open(user);
  await user.keyboard("web client");
  await waitFor(() => expect(titles()[0]).toBe("Web client parity"));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(row("Web client parity")).toHaveClass("is-selected"));
  expect(absent("Checkout copy")).toBe(true);
});

const { getItem, setItem } = Storage.prototype;
afterEach(() => Object.assign(Storage.prototype, { getItem, setItem }));

test("the switcher works with storage that throws", async () => {
  Storage.prototype.getItem = function (key: string) {
    if (key === "vendetta.visits") throw new DOMException("denied", "SecurityError");
    return getItem.call(this, key);
  };
  Storage.prototype.setItem = function (key: string, value: string) {
    if (key === "vendetta.visits") throw new DOMException("full", "QuotaExceededError");
    return setItem.call(this, key, value);
  };
  const { user } = await openApp("#/topic/t5");
  await openRow(user, "Checkout copy");
  await open(user);
  await waitFor(() => expect(titles().slice(0, 2)).toEqual(["Product photos", "Checkout copy"]));
});
