// A chat's window: it holds rows as drawn, so a long run of folded in-between
// responses never hides a short chat's older messages behind Show earlier.
import { expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

/** The Checkout copy chat with 60 in-between responses after its few messages. */
async function withSteps(foldResponses: string) {
  const app = await openApp("#/topic/t4", { prefs: { foldResponses }, before: () => mock("/steps?topic=t4&n=60") });
  return { ...app, chat: within(screen.getByRole("main", { name: "Checkout copy" })) };
}

test("folded, 60 in-between responses are one row: the whole short chat shows, no Show earlier", async () => {
  const { chat } = await withSteps("true");
  await waitFor(() => expect(all(".folded", screen.getByRole("main", { name: "Checkout copy" }))).toHaveLength(1));
  expect(chat.getByText("Make the checkout copy shorter and friendlier.")).toBeInTheDocument();
  expect(chat.queryByRole("button", { name: "Show earlier messages" })).toBeNull();
});

test("unfolded, the newest 60 rows show, and Show earlier brings the older ones that exist", async () => {
  const { chat, user } = await withSteps("false");
  const earlier = await chat.findByRole("button", { name: "Show earlier messages" });
  expect(chat.queryByText("Make the checkout copy shorter and friendlier.")).toBeNull();
  await user.click(earlier);
  await chat.findByText("Make the checkout copy shorter and friendlier.");
  await waitFor(() => expect(chat.queryByRole("button", { name: "Show earlier messages" })).toBeNull());
});
