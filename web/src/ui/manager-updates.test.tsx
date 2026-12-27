// The web client against the mock endpoint: the Manager updates setting in Settings, and a manager's own
// Notify on team updates / Quiet team updates in its menus.
import { expect, test } from "vitest";
import { agentsSent, chatTitle, go, openApp, openRow, poll, row, screen, waitFor, type Opened } from "../test/app";

const toasted = (text: string) => poll(() => document.querySelector(".toast")?.textContent ?? "", (t) => expect(t).toContain(text));
const rightClick = (user: Opened["user"], target: Element) => user.pointer({ keys: "[MouseRight]", target });
async function pick(user: Opened["user"], name: string) {
  const item = await screen.findByRole("menuitem", { name });
  await waitFor(() => expect(item).toBeEnabled());
  await user.click(item);
}

test("the Manager updates switch reads the setting and writes it", async () => {
  const { user } = await openApp("#/");
  go("#/settings");
  const toggle = await screen.findByRole("switch", { name: "Manager updates" });
  expect(screen.getByText(/A manager's replies to its team's updates alert you too\./)).toBeInTheDocument();
  await waitFor(() => expect(toggle).toBeEnabled());
  expect(toggle).toHaveAttribute("aria-checked", "false");
  await user.click(toggle);
  await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
  await poll(() => agentsSent("set_team_updates"), (sent) => expect([...sent]).toEqual([{ on: true }]));
  await user.click(toggle);
  await poll(() => agentsSent("set_team_updates"), (sent) => expect([...sent]).toEqual([{ on: true }, { on: false }]));
  await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "false"));
});

test("a manager's row menu offers Notify on team updates, then Quiet team updates", async () => {
  const { user } = await openApp("#/");
  await rightClick(user, row("Fix the HUD resize"));
  await pick(user, "Notify on team updates");
  await poll(() => agentsSent("set_team_updates"), (sent) => expect([...sent]).toEqual([{ topic: "t2", on: true }]));
  await toasted("Fix the HUD resize notifies on team updates");
  await rightClick(user, row("Fix the HUD resize"));
  expect(await screen.findByRole("menuitem", { name: "Quiet team updates" })).toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: "Notify on team updates" })).toBeNull();
  await pick(user, "Quiet team updates");
  await toasted("Fix the HUD resize keeps team updates quiet");
  await poll(() => agentsSent("set_team_updates"), (sent) => expect([...sent].at(-1)).toEqual({ topic: "t2", on: false }));
});

test("a chat that manages no team has no team-update item", async () => {
  const { user } = await openApp("#/");
  await rightClick(user, row("Checkout copy"));
  await screen.findByRole("menuitem", { name: "Mute" });
  expect(screen.queryByRole("menuitem", { name: /team updates/i })).toBeNull();
});

test("the open manager chat's bar menu sends the same request", async () => {
  const { user } = await openApp("#/");
  await openRow(user, "Fix the HUD resize");
  await user.click(chatTitle("Fix the HUD resize"));
  await pick(user, "Notify on team updates");
  await poll(() => agentsSent("set_team_updates"), (sent) => expect([...sent]).toEqual([{ topic: "t2", on: true }]));
});
