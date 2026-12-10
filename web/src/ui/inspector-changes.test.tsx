// The inspector's Changes: the changes the chat's agent opened and, for a
// manager, its team's, each with its state and line counts, opening the change
// on a click; no section for a chat with none.
import { expect, test } from "vitest";
import { go, openApp, screen, waitFor, within } from "../test/app";

const inspector = () => within(screen.getByRole("complementary", { name: /^About / }));
const changes = () => inspector().queryByRole("region", { name: "Changes" });
const titles = () => [...(changes()?.querySelectorAll(".inspector__change-title") ?? [])].map((el) => el.textContent);
const rowOf = (title: string) => within(changes()!).getAllByRole("button").find((el) => el.textContent?.includes(title))!;

test("an agent's changes show beside its chat, each with its state and counts, and open on a click", async () => {
  const { user } = await openApp("#/topic/t1");
  // Its own, not one it no longer shows (the mock's hidden change).
  await waitFor(() => expect(titles()).toEqual(["Reconnect the app link with backoff"]));
  const row = rowOf("Reconnect the app link with backoff");
  expect(row).toHaveTextContent("Open");
  expect(row.querySelector(".num")?.textContent).toMatch(/^\+\d+ −\d+$/);
  await user.click(row);
  await waitFor(() => expect(location.hash).toMatch(/^#\/p\/diff\/change-/));
  await screen.findByRole("main", { name: "Reconnect the app link with backoff" });
});

test("a manager's inspector lists its own changes and its team's, and follows the chat shown", async () => {
  await openApp("#/topic/t2");
  await waitFor(() => expect(titles()).toEqual(["Keep the HUD card on screen after a resize", "Reconnect the app link with backoff"]));
  // A lead with none of its own: its members', at their states.
  go("#/topic/t16");
  await waitFor(() => expect(titles()).toEqual(["Invoice totals in minor units", "Ledger test fixtures from one builder"]));
  expect(rowOf("Invoice totals in minor units")).toHaveTextContent("Closed");
  go("#/topic/t4");
  await waitFor(() => expect(titles()).toEqual(["Shorter shipping note at checkout"]));
  expect(rowOf("Shorter shipping note at checkout")).toHaveTextContent("Merged");
  // No changes, no section.
  go("#/topic/t6");
  await waitFor(() => expect(inspector().getByRole("heading", { name: /^Resumed audit/ })).toBeInTheDocument());
  expect(changes()).toBeNull();
});
