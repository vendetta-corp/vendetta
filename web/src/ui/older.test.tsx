// A reconnect after the app plugin restarts fills the messages between what the page held and
// the snapshot's 20 newest. Scrolling up for older pages: e2e/older.spec.ts.
import { expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

const laidOut = () => all(".chat__scroll [data-message]").map((r) => r.dataset.message!);

test("a reconnect after a restart fills the messages between what was held and the snapshot", async () => {
  const { user } = await openApp("#/topic/t4");
  const chat = () => within(screen.getByRole("main", { name: "Checkout copy" }));
  const held = laidOut();
  expect(held.length).toBeGreaterThan(0);
  await mock("/window?n=20");
  // 80 came while away; the restarted plugin's snapshot carries the 20 newest.
  await mock("/restart?topic=t4&add=80");
  await waitFor(() => expect(chat().getByText("While away 79.")).toBeInTheDocument(), { timeout: 15_000 });
  // Asked without scrolling: a page of 50, then the rest down to what was held.
  const older = async () => JSON.parse(await mock("/older")) as { topic?: string }[];
  await waitFor(async () => expect(await older()).toHaveLength(2));
  expect((await older()).every((r) => r.topic === "t4")).toBe(true);
  // More than the window shows: Show earlier lays out the rest, held here.
  for (let earlier; (earlier = chat().queryByRole("button", { name: "Show earlier messages" })); ) await user.click(earlier);
  await waitFor(() => expect(chat().getByText("While away 0.", { exact: true })).toBeInTheDocument());
  const ids = laidOut();
  for (const id of held) expect(ids).toContain(id);
  expect(new Set(ids).size).toBe(ids.length);
  expect(ids.length).toBe(held.length + 80);
}, 30_000);
