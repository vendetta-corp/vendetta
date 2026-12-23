// An ended conversation another person shares, beside one's own: what its row in History, its card on
// the Overview and its Resume dialog offer and say. Ana shares recipes with this person, who has a
// project of that name too.
import { afterEach, expect, test } from "vitest";
import { agentsSent, all, mock, openApp, poll, screen, showHistory, startSelecting, waitFor, within } from "../test/app";

const open = (route?: string) => openApp(route, { width: 1280, height: 800, before: () => mock("/sharing?on") });
afterEach(() => mock("/sharing?off"));

const row = (title: string) => {
  const found = all(".row--history").find((el) => el.querySelector(".row__title")?.textContent === title);
  if (!found) throw new Error(`no history row ${title}`);
  return found;
};
const card = (title: string) => within(screen.getByRole("main", { name: "Overview" })).getByRole("group", { name: title });
type User = Awaited<ReturnType<typeof openApp>>["user"];
/** The items of the menu of the row or card `of` titled `title`, open. */
const menu = async (user: User, of: typeof row, title: string) => {
  await user.click(await waitFor(() => within(of(title)).getByRole("button", { name: `Actions for ${title}` })));
  return within(await screen.findByRole("menu"))
    .getAllByRole("menuitem")
    .map((el) => el.textContent?.trim());
};

test("History offers no Keep, Make ephemeral or Delete on what another person shares, ended or live; one's own keeps its menu", async () => {
  const { user } = await open();
  await showHistory(user);
  await waitFor(() => row("Freezer soups"));
  expect(row("Freezer soups")).toHaveTextContent("recipes · Ana");
  expect(within(row("Freezer soups")).queryByRole("button", { name: "Delete Freezer soups" })).toBeNull();
  expect(await menu(user, row, "Freezer soups")).toEqual(["Resume"]);
  await user.keyboard("{Escape}");
  expect(await menu(user, row, "Meal plan")).toEqual(["Open chat"]);
  await user.keyboard("{Escape}");
  expect(within(row("Scale the bread recipe")).getByRole("button", { name: "Delete Scale the bread recipe" })).toBeInTheDocument();
  expect(await menu(user, row, "Scale the bread recipe")).toEqual(["Resume", "Keep", "Make ephemeral", "Delete conversation"]);
});

test("a shared ended card resumes at its sharer's, starts an agent there, and offers no Delete", async () => {
  const creates = agentsSent("create");
  const { user } = await open("#/p/dashboard/overview");
  expect(await menu(user, card, "Freezer soups")).toEqual(["Resume", "Open project", "New agent in recipes · Ana"]);
  await user.click(screen.getByRole("menuitem", { name: "Resume" }));
  const dialog = await screen.findByRole("dialog", { name: "Resume Freezer soups?" });
  expect(dialog).toHaveTextContent("Resumes the conversation in recipes · Ana.");
  await user.keyboard("{Escape}");
  // One's own card offers as before.
  expect(await menu(user, card, "Personal coach")).toEqual(["Resume", "Open project", "New agent in peak-coach", "Delete conversation"]);
  await user.keyboard("{Escape}");
  await menu(user, card, "Freezer soups");
  await user.click(screen.getByRole("menuitem", { name: "New agent in recipes · Ana" }));
  await poll(() => creates.length, (n) => expect(n).toBe(1));
  expect(creates[0]).toMatchObject({ group: "g-peer-ana-recipes" });
});

test("a shared card starts no agent while its sharer is out of reach", async () => {
  const { user } = await openApp("#/p/dashboard/overview", { width: 1280, height: 800, before: async () => { await mock("/sharing?on"); await mock("/sharing/peer?name=ana&state=unreachable"); } });
  expect(await menu(user, card, "Freezer soups")).toEqual(["Resume", "Open project"]);
});

test("an ended conversation says its sharer is out of reach as a live one does, and stops saying so once they are back", async () => {
  const { user } = await open();
  await showHistory(user);
  const says = (title: string) => row(title).querySelector(".place")?.textContent;
  await waitFor(() => row("Freezer soups"));
  // Boris is out of reach from the start; Ana is not.
  expect(says("Trip notes")).toMatch(/^Boris offline · .*trip/);
  expect(says("Book the hostel")).toMatch(/^Boris offline · .*trip/);
  expect(row("Book the hostel").querySelector(".place__part.is-down")).toHaveTextContent("Boris offline");
  expect(says("Freezer soups")).not.toContain("offline");
  await mock("/sharing/peer?name=ana&state=unreachable");
  await waitFor(() => expect(says("Freezer soups")).toMatch(/^Ana offline · .*recipes/));
  await mock("/sharing/peer?name=ana&state=linked");
  await waitFor(() => expect(says("Freezer soups")).not.toContain("offline"));
});

test("choosing one of another person's chats turns Delete and the team actions off for the whole choice", async () => {
  const { user } = await open("#/");
  await startSelecting(user);
  const bar = within(screen.getByRole("toolbar", { name: "Selected agents" }));
  const offered = () => ["New manager", "Add to manager…", "Delete"].map((name) => !bar.getByRole<HTMLButtonElement>("button", { name }).disabled);
  await user.click(screen.getByRole("checkbox", { name: "Select Checkout copy" }));
  expect(offered()).toEqual([true, true, true]);
  await user.click(screen.getByRole("checkbox", { name: "Select Meal plan" }));
  expect(offered()).toEqual([false, false, false]);
  // Hers alone too, and one's own again as before.
  await user.click(screen.getByRole("checkbox", { name: "Select Checkout copy" }));
  expect(offered()).toEqual([false, false, false]);
  await user.click(screen.getByRole("checkbox", { name: "Select Meal plan" }));
  await user.click(screen.getByRole("checkbox", { name: "Select Checkout copy" }));
  expect(offered()).toEqual([true, true, true]);
});
