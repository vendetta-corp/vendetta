// An agent's Progress: the strip on the message box, the card and updates in the chat,
// and replying to an item, played from fixtures/app/progress-plan.json through the mock.
// How the strip fits a phone: e2e/progress.spec.ts.
import { expect, test } from "vitest";
import { all, go, mock, openApp, poll, reloadApp, screen, sentFrames, strip, waitFor, within } from "../test/app";

const step = (topic: string, n: number) => mock(`/progress?topic=${topic}&step=${n}`);
const chatOf = (name: string) => screen.getByRole("main", { name });
const part = (selector: string) => strip()?.querySelector<HTMLElement>(selector) ?? null;
const texts = (els: Element[]) => els.map((el) => el.textContent);
const composer = () => screen.getByRole("textbox", { name: "Message" });

test("the strip sums up the plan, whatever the agent's state, and goes when it is cleared", async () => {
  await openApp("#/topic/t4");
  expect(strip()).toBeNull();
  await step("t4", 0);
  // Not working: no state, the item in progress and the count.
  await waitFor(() => expect(part(".strip__count")).toHaveTextContent(/^0\/5$/));
  expect(part(".strip__count")).toHaveAccessibleName("0 of 5 done");
  expect(part(".state-dot")).toBeNull();
  expect(part(".strip__text")).toHaveTextContent(/^Fix login token refresh$/);
  expect(part(".strip__blocked")).toBeNull();
  await step("t4", 1);
  await waitFor(() => expect(part(".strip__count")).toHaveTextContent(/^1\/5$/));
  expect(part(".strip__text")).toHaveTextContent(/^Tests for expired tokens$/);
  await step("t4", 2);
  await step("t4", 3);
  // Nothing in progress: the next item.
  await waitFor(() => expect(part(".strip__count")).toHaveTextContent(/^2\/5$/));
  expect(part(".strip__text")).toHaveTextContent(/^Migrate stored sessions$/);
  // All done, it stays with no step: the kit's bar names none once the plan is done.
  await step("t4", 4);
  await waitFor(() => expect(part(".strip__count")).toHaveTextContent(/^5\/5$/));
  expect(part(".strip__text")).toHaveTextContent(/^Plan finished$/);
  // An older revision of the plan changes nothing on the strip.
  await step("t4", 1);
  // The steps' messages have all arrived: the card, and the updates of steps 1
  // and 2 and of step 1 played again.
  const chat = within(chatOf("Checkout copy"));
  await waitFor(() => expect(chat.getAllByRole("group", { name: "Progress update" })).toHaveLength(3));
  expect(chat.getAllByRole("group", { name: "Progress" })).toHaveLength(1);
  expect(part(".strip__count")).toHaveTextContent(/^5\/5$/);
  // Cleared: the strip goes, and the chat posts nothing.
  const count = all(".message", chatOf("Checkout copy")).length;
  await step("t4", 6);
  await waitFor(() => expect(strip()).toBeNull());
  expect(all(".message", chatOf("Checkout copy"))).toHaveLength(count);
});

test("while the agent works the strip says the plan's step and how long, without the tool call", async () => {
  await openApp("#/topic/t1");
  await step("t1", 0);
  await waitFor(() => expect(part(".strip__count")).toHaveTextContent(/^0\/5$/));
  expect(part(".strip__text")).toHaveTextContent(/^Fix login token refresh$/);
  expect(part(".state-dot.is-turning")).not.toBeNull();
  expect(part(".strip__since")).not.toBeNull();
  expect(strip()).not.toHaveTextContent("bun run e2e");
});

test("a blocked item counts in the strip", async () => {
  const { user } = await openApp("#/topic/t4");
  const plan = JSON.parse(await mock("/progress?topic=t4&plan=1"));
  await waitFor(() => expect(part(".strip__count")).toHaveTextContent(/^1\/5$/));
  expect(part(".strip__blocked")).toBeNull();
  plan.rev += 1;
  plan.summary.blocked = 1;
  plan.summary.pending -= 1;
  plan.phases[0].items[2].status = "blocked";
  await mock(`/progress?topic=t4&set=${encodeURIComponent(JSON.stringify(plan))}`);
  await waitFor(() => expect(part(".strip__blocked")).toHaveTextContent(/^1 blocked$/));
  await user.click(screen.getByRole("button", { name: /^Show Progress/ }));
  await waitFor(() => expect(within(all(".details .progress-item")[2]).getByRole("img", { name: "Blocked" })).toBeInTheDocument());
});

test("the strip opens the plan: each item with its status, chat, change, and reply", async () => {
  const { user } = await openApp("#/topic/t4");
  await step("t4", 0);
  await step("t4", 1);
  const chat = () => within(chatOf("Checkout copy"));
  await user.click(await chat().findByRole("button", { name: /^Show Progress/ }));
  const list = () => chatOf("Checkout copy").querySelector<HTMLElement>(".details")!;
  const items = () => all(".progress-item", list());
  await waitFor(() => expect(items()).toHaveLength(5));
  await waitFor(() => expect(within(items()[0]).getByRole("img", { name: "Done" })).toBeInTheDocument());
  expect(within(items()[1]).getByRole("img", { name: "In progress" })).toBeInTheDocument();
  expect(within(items()[2]).getByRole("img", { name: "Pending" })).toBeInTheDocument();
  // The change holding its work opens its page.
  expect(within(items()[0]).getByRole("link", { name: "Changes" })).toHaveAttribute("href", "#/p/diff/change-ab12cd34");
  expect(within(items()[1]).queryByRole("link", { name: "Changes" })).toBeNull();
  // Every item takes a reply; only linked ones open a chat.
  expect(within(list()).getAllByRole("button", { name: /^Reply to / })).toHaveLength(5);
  expect(items()[3].querySelector(".progress-link")).toBeNull();
  // Who does it, by the chat's name; a reply in it says so.
  expect(within(items()[0]).getByRole("button", { name: "Open Reply in Web client parity" })).toBeInTheDocument();
  // Its chat opens as a reference does.
  await user.click(within(items()[1]).getByRole("button", { name: "Open Resumed audit" }));
  await screen.findByRole("main", { name: "Resumed audit" });
  // Open stays open, chat to chat.
  go("#/topic/t4");
  await waitFor(() => expect(all(".details .progress-item", chatOf("Checkout copy"))).toHaveLength(5));
  await user.click(chat().getByRole("button", { name: /^Hide Progress/ }));
  await waitFor(() => expect(chatOf("Checkout copy").querySelector(".details")).toBeNull());
});

test("the chat shows the card once and a short update for each change, edited while newest", async () => {
  await openApp("#/topic/t4");
  const chat = () => within(chatOf("Checkout copy"));
  await step("t4", 0);
  const card = await chat().findByRole("group", { name: "Progress" });
  expect(chat().getAllByRole("group", { name: "Progress" })).toHaveLength(1);
  expect(card.querySelector(".progress-count")).toHaveTextContent(/^0\/5$/);
  expect(all(".progress-item", card)).toHaveLength(5);
  expect(within(card).getAllByRole("button", { name: /^Reply to / })).toHaveLength(5);
  await step("t4", 1);
  const updates = () => chat().queryAllByRole("group", { name: "Progress update" });
  await waitFor(() => expect(updates()).toHaveLength(1));
  expect(updates()[0].querySelector(".progress-count")).toHaveTextContent(/^1\/5$/);
  expect(texts(all(".progress-change__text", updates()[0]))).toEqual(["Fix login token refresh", "Tests for expired tokens"]);
  // The card shows the plan as created; the strip shows it now.
  expect(card.querySelector(".progress-count")).toHaveTextContent(/^0\/5$/);
  await step("t4", 2);
  await waitFor(() => expect(updates()).toHaveLength(2));
  expect(updates()[1].querySelector(".progress-change.is-added .progress-change__text")).toHaveTextContent(/^Migrate stored sessions$/);
  // The newest update, edited in place: done, added, removed.
  await step("t4", 3);
  await waitFor(() => expect(updates()[1].querySelector(".progress-count")).toHaveTextContent(/^2\/5$/));
  expect(updates()).toHaveLength(2);
  expect(texts(all(".progress-change__text", updates()[1]))).toEqual(["Tests for expired tokens", "Migrate stored sessions", "Update the auth docs"]);
  expect(updates()[1].querySelector(".progress-change.is-removed .progress-change__text")).not.toBeNull();
  // Edited in place, it says nothing of it.
  const newest = updates()[1].closest<HTMLElement>(".message")!;
  expect(newest.querySelector(".message__meta time")).not.toBeNull();
  expect(newest.querySelector(".message__meta")).not.toHaveTextContent("edited");
  // A card item no longer in the plan takes no reply.
  await waitFor(() => expect(within(card).queryByRole("button", { name: "Reply to Update the auth docs" })).toBeNull());
  expect(within(card).getAllByRole("button", { name: /^Reply to / })).toHaveLength(4);
  // Nor any of a replaced plan's.
  await mock("/progress?topic=t4&plan=1&id=p-new");
  await waitFor(() => expect(within(card).queryAllByRole("button", { name: /^Reply to / })).toHaveLength(0));
});

test("replying to an item quotes it in the composer and carries progress_item, one reference at a time", async () => {
  const frames = sentFrames(["send"]);
  const { user } = await openApp("#/topic/t4");
  await step("t4", 0);
  await step("t4", 1);
  const chat = () => within(chatOf("Checkout copy"));
  await user.click(await chat().findByRole("button", { name: /^Show Progress/ }));
  await user.click(await within(await waitFor(() => chatOf("Checkout copy").querySelector<HTMLElement>(".details")!)).findByRole("button", { name: "Reply to Fix login token refresh" }));
  const quote = () => chatOf("Checkout copy").querySelector(".composer__reply .reply-quote");
  await waitFor(() => expect(quote()).toHaveTextContent("Progress"));
  expect(quote()).toHaveTextContent("Fix login token refresh");
  await waitFor(() => expect(composer()).toHaveFocus());
  // Replying to a message takes its place.
  await user.pointer({ keys: "[MouseRight]", target: all(".message--agent", chatOf("Checkout copy")).find((el) => el.textContent?.includes("Almost yours"))!.querySelector(".bubble")! });
  await user.click(await screen.findByRole("menuitem", { name: "Reply" }));
  await waitFor(() => expect(quote()).not.toHaveTextContent("Fix login token refresh"));
  expect(quote()).toHaveTextContent("Agent");
  // And the item takes the message's.
  await user.click(within(chat().getByRole("group", { name: "Progress" })).getByRole("button", { name: "Reply to Fix login token refresh" }));
  await waitFor(() => expect(quote()).toHaveTextContent("Fix login token refresh"));
  expect(all(".composer__reply .reply-quote", chatOf("Checkout copy"))).toHaveLength(1);
  await user.click(composer());
  await user.paste("Did you also cover the expired-token case?");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(chatOf("Checkout copy").querySelector(".composer__reply")).toBeNull());
  await poll(() => frames.length, (n) => expect(n).toBe(1));
  expect(frames[0].progress_item).toEqual({ plan: "p-7f3a", item: "1" });
  expect(frames[0].reply_to).toBeUndefined();
  // The owner's message quotes the item, as a replied-to message.
  const mine = () => all(".message--owner", chatOf("Checkout copy")).find((el) => el.textContent?.includes("Did you also cover the expired-token case?"));
  await waitFor(() => expect(mine()?.querySelector(".reply-quote")).toHaveTextContent("Fix login token refresh"));
  await waitFor(() => expect(mine()!.querySelector(".receipt")).not.toBeNull());
});

test("a reply to an item no longer in the plan fails, as the server says", async () => {
  const { user } = await openApp("#/topic/t4");
  await step("t4", 0);
  const chat = () => within(chatOf("Checkout copy"));
  await user.click(within(await chat().findByRole("group", { name: "Progress" })).getByRole("button", { name: "Reply to Update the auth docs" }));
  // It went meanwhile, before the composer noticed.
  await step("t4", 1);
  await step("t4", 2);
  await step("t4", 3);
  await user.click(composer());
  await user.paste("Why drop the docs?");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(all(".message--owner", chatOf("Checkout copy")).find((el) => el.textContent?.includes("Why drop the docs?"))).toHaveTextContent("That Progress item is no longer in the plan"));
});

test("an agent running only for background work its turn left says so, with the time since its turn ended, the same on every open", async () => {
  await openApp("#/topic/t4");
  await mock(`/state?topic=t4&state=running&jobs=2&ended=${12 * 60_000}`);
  const said = () => [part(".strip__text")?.textContent, part(".strip__since")?.textContent];
  await waitFor(() => expect(said()).toEqual(["Background · 2 jobs", "12m"]));
  expect(part(".state-dot.is-turning")).not.toBeNull();
  // Opened again, it reads the same: the worker's time, not this device's.
  await reloadApp();
  await waitFor(() => expect(said()).toEqual(["Background · 2 jobs", "12m"]));
  // A real turn: Working, with its timer.
  await mock("/state?topic=t4&state=running");
  await waitFor(() => expect(part(".strip__text")).toHaveTextContent(/^Working$/));
  expect(part(".strip__since")).not.toBeNull();
});

test("an agent that compacts its conversation says so in a turn and between two, since when, and its messages stay", async () => {
  await openApp("#/topic/t4");
  const said = () => [part(".strip__text")?.textContent, part(".strip__since")?.textContent];
  const messages = () => all(".message", chatOf("Checkout copy")).length;
  const before = messages();
  expect(before).toBeGreaterThan(0);
  for (const state of ["running", "idle"]) {
    await mock(`/state?topic=t4&state=${state}&compacting=${2 * 60_000}`);
    await waitFor(() => expect(said()).toEqual(["Compacting…", "2m"]));
    expect(messages()).toBe(before);
  }
  await mock("/state?topic=t4&state=idle");
  await waitFor(() => expect(part(".strip__text")?.textContent ?? "").not.toContain("Compacting"));
});

test("a running turn's timer counts from when the worker says it began, the same on every open", async () => {
  await openApp("#/topic/t4");
  // A turn no owner prompt started (a manager's send, background work's wake), 15 minutes ago.
  await mock(`/state?topic=t4&state=running&started=${15 * 60_000}`);
  const elapsed = () => part(".strip__since");
  await waitFor(() => expect(elapsed()).toHaveTextContent(/^15m$/));
  // Opened again, and after a reconnect: still the worker's time, never this device's first sight.
  await reloadApp();
  await waitFor(() => expect(elapsed()).toHaveTextContent(/^15m$/));
  // A state change republished mid-turn keeps it.
  await mock(`/state?topic=t4&state=running&started=${15 * 60_000}`);
  await waitFor(() => expect(elapsed()).toHaveTextContent(/^15m$/));
  // The next turn starts its own.
  await mock("/state?topic=t4&state=idle");
  await mock("/state?topic=t4&state=running&started=0");
  await waitFor(() => expect(elapsed()).toHaveTextContent(/^\d+s$/));
});
