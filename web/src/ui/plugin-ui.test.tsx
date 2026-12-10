// Plugin UI against the mock's plugins: the dashboard's page kept current by patches
// (a card moving lanes under its key), its filter and counts, a chat menu contribution's
// action, home without the dashboard plugin, and nodes of kinds this client does not know.
// That the move animates: e2e/plugin-ui.spec.ts.
import { expect, test } from "vitest";
import { mock, openApp, poll, screen, sentFrames, waitFor, within } from "../test/app";

const SIZE = { width: 1280, height: 800 };
const dash = () => within(screen.getByRole("main", { name: "Overview" }));
const lane = (name: string) => within(dash().getByRole("region", { name }));
const count = (name: string) => dash().getByRole("region", { name }).querySelector(".dash-lane__head .dash-count__in");

test("a patch moves a card to another lane under the same key, without asking for the page again", async () => {
  const opened = sentFrames(["ui_open"]);
  await openApp("#/", SIZE);
  const copy = await waitFor(() => lane("Ready").getByRole("group", { name: "Checkout copy" }));
  const key = copy.getAttribute("data-card");
  expect(key).toMatch(/^agent:/);
  const asked = opened.length;
  await mock("/state?topic=t4&state=running");
  await waitFor(() => expect(lane("Working").getByRole("group", { name: "Checkout copy" })).toHaveAttribute("data-card", key!));
  expect(lane("Ready").queryByRole("group", { name: "Checkout copy" })).toBeNull();
  expect(opened.length).toBe(asked);
});

test("the page's filter and search narrow every lane and its count, and the nav shows the badge", async () => {
  const { user } = await openApp("#/", SIZE);
  const badge = () => [...document.querySelectorAll(".sidebar .nav-item")].find((el) => el.textContent?.includes("Overview"))?.querySelector(".nav-item__count");
  await waitFor(() => expect(badge()).toHaveTextContent(/^2$/));
  await waitFor(() => expect(count("Needs you")).toHaveTextContent(/^2$/));
  await user.click(within(dash().getByRole("toolbar", { name: "Filters" })).getByRole("button", { name: "vendetta" }));
  await waitFor(() => expect(dash().queryByRole("group", { name: "Checkout copy" })).toBeNull());
  expect(dash().getByRole("group", { name: "Web client parity" })).toBeInTheDocument();
  const working = lane("Working").getAllByRole("group").length;
  expect(count("Working")).toHaveTextContent(new RegExp(`^${working}$`));
  await user.type(dash().getByRole("searchbox", { name: "Search agents" }), "parity");
  await waitFor(() => expect(lane("Working").getAllByRole("group")).toHaveLength(1));
  expect(count("Working")).toHaveTextContent(/^1$/);
  expect(count("Needs you")).toHaveTextContent(/^0$/);
  expect(dash().getByRole("region", { name: "Needs you" })).toHaveTextContent("Nothing waiting");
  // The header stays while searching.
  expect(dash().getByRole("heading", { name: "Overview" })).toBeInTheDocument();
  // Kept for this page on this device.
  await waitFor(() => expect(JSON.parse(localStorage.getItem("vendetta.ui:dashboard:overview")!)).toEqual({ facets: { project: ["vendetta"] }, query: "parity" }));
});

test("a chat menu contribution calls its plugin with the chat and shows its notice", async () => {
  const { user } = await openApp("#/topic/t4", SIZE);
  const row = [...document.querySelectorAll<HTMLElement>(".sidebar .row")].find((el) => el.textContent?.includes("Checkout copy"))!;
  await user.pointer({ keys: "[MouseRight]", target: row });
  await user.click(await screen.findByRole("menuitem", { name: "Add note" }));
  await waitFor(() => expect(screen.getAllByRole("status").some((el) => el.textContent?.includes("Noted"))).toBe(true));
  // The notes plugin's calls; the inspector asks the diff plugin for the chat's changes on its own.
  const notes = async () => (JSON.parse(await mock("/ui-actions")) as { plugin: string }[]).filter((call) => call.plugin === "notes");
  await poll(notes, (n) => expect(n).toEqual([{ plugin: "notes", node: "note", context: { topic: "t4" } }]));
  // The chat's own menu has it too.
  await user.click(within(screen.getByRole("main", { name: "Checkout copy" })).getByRole("button", { name: "More" }));
  expect(await screen.findByRole("menuitem", { name: "Add note" })).toBeInTheDocument();
});

test("without the dashboard plugin, the desktop's home is the chat list and Overview leaves the nav", async () => {
  await openApp("#/", SIZE);
  await screen.findByRole("main", { name: "Overview" });
  await mock("/ui?dashboard=off");
  await waitFor(() => expect(screen.queryByRole("main", { name: "Overview" })).toBeNull());
  expect(screen.getByRole("heading", { name: "Pick a chat" })).toBeInTheDocument();
  expect([...document.querySelectorAll(".sidebar .nav-item")].filter((el) => el.textContent?.includes("Overview"))).toHaveLength(0);
  await mock("/ui?dashboard=on");
  await waitFor(() => expect(dash().getByRole("region", { name: "Needs you" })).toBeInTheDocument());
});

test("a node of an unknown kind is skipped with its subtree; marked required, the page asks for an update", async () => {
  await openApp("#/", SIZE);
  await waitFor(() => expect(dash().getByRole("group", { name: "Checkout copy" })).toBeInTheDocument());
  await mock("/ui?extra=1");
  // The patch has landed once another change after it has.
  await mock("/state?topic=t4&state=running");
  await waitFor(() => expect(lane("Working").getByRole("group", { name: "Checkout copy" })).toBeInTheDocument());
  expect(dash().queryByText("From the future")).toBeNull();
  await mock("/ui?extra=1&required=1");
  await waitFor(() => expect(dash().getByRole("heading", { name: "Update the app to see this page" })).toBeInTheDocument());
  expect(dash().queryByRole("group", { name: "Checkout copy" })).toBeNull();
});
