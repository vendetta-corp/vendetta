// Mark as Read reaches everything beneath what it is chosen on: a chat, a manager's team wherever it runs,
// a project as it shows, and a selection; one toast says how many chats it marked.
import { expect, test } from "vitest";
import { all, openApp, screen, sentFrames, waitFor, within } from "../test/app";

// docs-site: Docs lead has one unread reply; its member Changelog sweep, running in acme-art.shop, has three,
// and API reference lead's own team two more, one each.
const team = ["Docs lead", "Changelog sweep", "API reference lead", "Endpoint examples", "Error codes table"];

/** The first chat-list row titled exactly `title`. */
const titledRow = (title: string) => all(".sidebar .row").find((r) => r.querySelector(".row__title")?.textContent === title)!;
const unreadIn = (titles: string[]) => titles.map((t) => all(".badge", titledRow(t)).map((b) => b.textContent).join(""));
const toast = () => document.querySelector(".toast");
const project = () => all(".project").find((el) => el.textContent?.includes("docs-site"))!;

test("a project's Mark as read marks every chat it shows, its manager's team elsewhere and muted chats included", async () => {
  const { user } = await openApp("#/");
  await waitFor(() => expect(unreadIn(["Docs lead", "Changelog sweep"])).toEqual(["1", "3"]));
  await user.click(within(project()).getByRole("button", { name: "Actions for docs-site" }));
  await user.click(await screen.findByRole("menuitem", { name: "Mark as read" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Marked 5 chats as read$/));
  await waitFor(() => expect(unreadIn(team)).toEqual(["", "", "", "", ""]));
  // Nothing left to mark: the menu no longer offers it.
  await user.click(within(project()).getByRole("button", { name: "Actions for docs-site" }));
  await screen.findByRole("menuitem", { name: "Open project" });
  expect(screen.queryByRole("menuitem", { name: "Mark as read" })).toBeNull();
});

test("a manager's Mark as read marks its team at any depth, each chat once", async () => {
  const { user } = await openApp("#/");
  await user.pointer({ keys: "[MouseRight]", target: titledRow("Docs lead") });
  await user.click(await screen.findByRole("menuitem", { name: "Mark as read" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Marked 5 chats as read$/));
  await waitFor(() => expect(unreadIn(team)).toEqual(["", "", "", "", ""]));
});

test("a selection's Mark as Read marks each chosen chat and a chosen manager's team", async () => {
  const { user } = await openApp("#/");
  await waitFor(() => expect(unreadIn(["Checkout copy"])).toEqual(["2"]));
  await user.click(screen.getByRole("button", { name: "Select agents" }));
  await user.click(screen.getByRole("checkbox", { name: "Select Checkout copy" }));
  await user.click(screen.getAllByRole("checkbox", { name: "Select API reference lead" })[0]);
  await user.click(within(screen.getByRole("toolbar", { name: "Selected agents" })).getByRole("button", { name: "Mark as Read" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Marked 4 chats as read$/));
  expect(screen.queryByRole("toolbar", { name: "Selected agents" })).toBeNull();
  await waitFor(() => expect(unreadIn(["Checkout copy", "API reference lead", "Endpoint examples", "Error codes table", "Docs lead"])).toEqual(["", "", "", "", "1"]));
});

test("the project screen's Mark as read marks what it lists, then goes", async () => {
  const { user } = await openApp("#/project/docs-site");
  const main = () => within(screen.getByRole("main", { name: "docs-site" }));
  await user.click(await waitFor(() => main().getByRole("button", { name: "Mark as read" })));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Marked 5 chats as read$/));
  await waitFor(() => expect(main().queryByRole("button", { name: "Mark as read" })).toBeNull());
});

test("a phone's project header marks its chats as read", async () => {
  const { user } = await openApp("#/", { width: 390, height: 844 });
  await user.click(within(project()).getByRole("button", { name: "Actions for docs-site" }));
  await user.click(await screen.findByRole("menuitem", { name: "Mark as read" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Marked 5 chats as read$/));
  await waitFor(() => expect(unreadIn(team)).toEqual(["", "", "", "", ""]));
});

for (const size of [
  { name: "desktop", width: 1600, height: 1000 },
  { name: "phone", width: 390, height: 844 },
]) {
  test(`Mark all as read asks in place, then marks every unread chat in one request (${size.name})`, async () => {
    const { user } = await openApp("#/", size);
    const reads = sentFrames(["read"]);
    await waitFor(() => expect(unreadIn(["Docs lead", "Checkout copy"])).toEqual(["1", "2"]));
    const head = () => within(document.querySelector<HTMLElement>(".sidebar__head")!);
    await user.click(head().getByRole("button", { name: "Mark all as read" }));
    // Asked in place: nothing is marked yet.
    const confirm = await waitFor(() => head().getByRole("button", { name: /^Mark \d+ chats as read$/ }));
    const count = Number(confirm.textContent!.match(/\d+/)![0]);
    expect(count).toBeGreaterThan(5);
    expect(unreadIn(["Docs lead", "Checkout copy"])).toEqual(["1", "2"]);
    await user.click(confirm);
    await waitFor(() => expect(toast()).toHaveTextContent(new RegExp(`^Marked ${count} chats as read$`)));
    await waitFor(() => expect(all(".sidebar .badge")).toHaveLength(0));
    expect(head().queryByRole("button", { name: /Mark all as read|chats as read/ })).toBeNull();
    await waitFor(() => expect(reads.length).toBe(1));
    expect(reads[0].reads).toHaveLength(count);
  });
}

test("Mark all as read stops asking after a while, marking nothing", async () => {
  const { user } = await openApp("#/");
  const head = () => within(document.querySelector<HTMLElement>(".sidebar__head")!);
  await user.click(head().getByRole("button", { name: "Mark all as read" }));
  await waitFor(() => expect(head().getByRole("button", { name: /^Mark \d+ chats as read$/ })).toBeInTheDocument());
  await waitFor(() => expect(head().getByRole("button", { name: "Mark all as read" })).toBeInTheDocument(), { timeout: 6_000 });
  expect(unreadIn(["Checkout copy"])).toEqual(["2"]);
});
