// The web client against the mock endpoint: refresh, the terminal, stop, restart, and interrupt.
// A link replaced after the page was hidden, deflated frames, Stopping's clock, and the menu's
// place at each size: e2e/agent-actions.spec.ts.
import { expect, test } from "vitest";
import { type Opened, all, mock, openApp, openRow, row, screen, sentFrames, waitFor, within } from "../test/app";

const rightClick = (user: Opened["user"], target: Element) => user.pointer({ keys: "[MouseRight]", target });
const more = (user: Opened["user"], name: string) => user.click(within(screen.getByRole("main", { name })).getByRole("button", { name: "More" }));
async function pick(user: Opened["user"], name: string) {
  const item = await screen.findByRole("menuitem", { name });
  await waitFor(() => expect(item).toBeEnabled());
  await user.click(item);
}
const title = () => document.querySelector(".chat__title");
const messageCount = () => all(".message").length;

/** Records, from now, each text the refresh pill shows. */
function pillTexts(): string[] {
  const seen: string[] = [];
  new MutationObserver(() => {
    const text = document.querySelector(".pull-up--pill")?.textContent;
    if (text && seen.at(-1) !== text) seen.push(text);
  }).observe(document.body, { childList: true, subtree: true, characterData: true });
  return seen;
}

test("refreshes a chat to bring back a reply it missed", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock(`/missed?topic=t4&text=${encodeURIComponent("The reply that got lost")}`);
  expect(screen.queryByText("The reply that got lost")).toBeNull();
  const pill = pillTexts();
  await more(user, "Checkout copy");
  await pick(user, "Refresh");
  expect(await within(screen.getByRole("main", { name: "Checkout copy" })).findByText("The reply that got lost")).toBeInTheDocument();
  await waitFor(() => expect(pill).toContain("Up to date"));
});

test("refreshes with what it holds, so a snapshot leaves out history it has", async () => {
  const hellos = sentFrames(["hello"]);
  const { user } = await openApp("#/topic/master");
  const chat = () => within(screen.getByRole("main", { name: "Master" }));
  expect(await chat().findByText("What needs my attention today?")).toBeInTheDocument();
  const pill = pillTexts();
  await more(user, "Master");
  await pick(user, "Refresh");
  await waitFor(() => expect(pill).toContain("Up to date"));
  const hello = hellos.at(-1) as { epoch: string; known?: string[] } | undefined;
  expect(hello?.epoch).toBe("");
  expect(hello?.known?.length).toBeGreaterThan(0);
  // Left out of the snapshot, the history it held is still shown.
  expect(chat().getByText("What needs my attention today?")).toBeInTheDocument();
});

test("previews a chat's end beside its menu", async () => {
  const { user } = await openApp();
  await rightClick(user, row("Checkout copy"));
  await waitFor(() => expect(document.querySelector(".preview")).toHaveTextContent("Almost yours"));
});

test("reads the terminal without posting in the chat; the inspector has no Status, its state already at its top", async () => {
  const { user } = await openApp("#/topic/t4");
  const before = messageCount();
  const inspector = within(document.querySelector<HTMLElement>(".inspector")!);
  expect(inspector.queryByRole("button", { name: "Status" })).toBeNull();
  await user.click(inspector.getByRole("button", { name: "Terminal" }));
  await waitFor(() => expect(document.querySelector(".inspector .terminal pre")).toHaveTextContent("33 pass"));
  expect(messageCount()).toBe(before);
});

test("stops an agent after confirming, without a message in its chat", async () => {
  const sent = sentFrames(["send", "agents"]);
  const { user } = await openApp("#/topic/t4", { delays: { "agents.stop": 1200 } });
  const before = messageCount();
  await more(user, "Checkout copy");
  await pick(user, "Stop agent");
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Stop agent" }));
  await waitFor(() => expect(within(document.querySelector<HTMLElement>(".chat__head")!).getByRole("status", { name: "Stopping" })).toBeInTheDocument());
  expect(within(row("Checkout copy")).getByRole("status", { name: "Stopping" })).toBeInTheDocument();
  await waitFor(() => expect(title()).toHaveTextContent("Exited"));
  await waitFor(() => expect(screen.queryByRole("status", { name: "Stopping" })).toBeNull());
  expect(messageCount()).toBe(before);
  expect(sent.filter((f) => f.type === "send")).toEqual([]);
  expect(sent.filter((f) => f.action === "stop").map((f) => f.args)).toEqual([{ topic: "t4" }]);
  expect(document.querySelector(".toast")).toBeNull();
  // A refusal is shown as is, and the agent keeps running.
  await mock(`/fail?request=agents.stop&message=${encodeURIComponent("Nothing was stopped: answer its question first.")}`);
  await openRow(user, "Web client parity");
  await screen.findByRole("main", { name: "Web client parity" });
  await more(user, "Web client parity");
  await pick(user, "Stop agent");
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Stop agent" }));
  await waitFor(() => expect(document.querySelector(".toast--error")).toHaveTextContent(/^Nothing was stopped: answer its question first\.$/));
  expect(title()).toHaveTextContent("Running");
});

test("an agent on an older build says so and restarts; a busy one restarts after confirming", async () => {
  const restarts = sentFrames(["agents"]);
  const { user } = await openApp("#/topic/t9");
  const label = "Claude 2.1.330 · update available";
  const head = () => document.querySelector(".chat__head");
  const restart = () => within(document.querySelector<HTMLElement>(".chat__actions")!).queryByRole("button", { name: "Restart" });
  await waitFor(() => expect(head()).toHaveTextContent(label));
  expect(row("Pantry sync")).toHaveTextContent(label);
  await user.click(restart()!);
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Restarted$/));
  await waitFor(() => expect(head()).not.toHaveTextContent("update available"));
  expect(restart()).toBeNull();
  expect(restarts.filter((f) => f.action === "restart").map((f) => f.args)).toEqual([{ topic: "t9" }]);
  // Working, it asks first, then restarts it anyway.
  const again = await openApp("#/topic/t14");
  await more(again.user, "Endpoint examples");
  await pick(again.user, "Restart agent");
  const dialog = await screen.findByRole("dialog");
  await waitFor(() => expect(within(dialog).getByRole("heading")).toHaveTextContent(/^Restart this agent\?$/));
  expect(dialog).toHaveTextContent("It is working or waiting on a question. Restart it anyway? Its current turn stops.");
  expect(document.querySelector(".toast--error")).toBeNull();
  await again.user.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Restart" }));
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Restarted$/));
  await waitFor(() => expect(title()).toHaveTextContent("Ready"));
  expect(restarts.filter((f) => f.action === "restart").map((f) => f.args)).toEqual([{ topic: "t14" }, { topic: "t14", force: true }]);
});

test("interrupts a running agent's turn once, without a message in its chat", async () => {
  const sent = sentFrames(["send", "agents"]);
  const { user } = await openApp("#/topic/t1", { delays: { "agents.interrupt": 1200 } });
  const before = messageCount();
  await more(user, "Web client parity");
  await pick(user, "Interrupt");
  await waitFor(() => expect(within(document.querySelector<HTMLElement>(".chat__head")!).getByRole("status", { name: "Interrupting" })).toBeInTheDocument());
  // While it is on its way, another cannot be sent.
  await more(user, "Web client parity");
  expect(await screen.findByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(title()).toHaveTextContent("Ready"));
  await waitFor(() => expect(screen.queryByRole("status", { name: "Interrupting" })).toBeNull());
  expect(messageCount()).toBe(before);
  expect(sent.filter((f) => f.type === "send")).toEqual([]);
  expect(sent.filter((f) => f.action === "interrupt").map((f) => f.args)).toEqual([{ topic: "t1" }]);
  expect(document.querySelector(".toast")).toBeNull();
  await more(user, "Web client parity");
  expect(await screen.findByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
});

test("shows why an interrupt was refused, and the turn goes on", async () => {
  // The turn ends on its own before the interrupt reaches the agent.
  const { user } = await openApp("#/topic/t4", { delays: { "agents.interrupt": 4000 } });
  await user.click(screen.getByRole("textbox", { name: "Message" }));
  await user.paste("Shorter please");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(title()).toHaveTextContent("Running"));
  await more(user, "Checkout copy");
  await pick(user, "Interrupt");
  await waitFor(() => expect(all(".message--agent").some((el) => el.textContent?.includes("Here is my answer"))).toBe(true), { timeout: 8000 });
  await waitFor(() => expect(document.querySelector(".toast--error")).toHaveTextContent(/^The agent isn't working on a turn\. Nothing was interrupted\.$/), { timeout: 8000 });
  expect(title()).toHaveTextContent("Ready");
});
