// Deleting asks once where Delete was chosen, then runs the agents delete action:
// no chat opens and nothing is sent into one. Refusals show there; several go in one go.
import { expect, test } from "vitest";
import { mock, openApp, openRow, row, screen, sentFrames, waitFor, within } from "../test/app";

const MESSAGE = "This deletes the chat and its history in Vendetta, with its Telegram topics and Discord channels. Files on disk stay.";
const SEVERAL = "This deletes the chats and their history in Vendetta, with their Telegram topics and Discord channels. Files on disk stay.";
const deletes = async () => JSON.parse(await mock("/deletes")) as Record<string, unknown>[];
const rowGone = (title: string) => () => expect(() => row(title)).toThrow();
const toast = () => document.querySelector(".toast");
const texts = () => sentFrames(["send"]).map((f) => f.text);

for (const size of [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1280, height: 900 },
]) {
  test(`a row's menu asks right there and deletes; no chat opens (${size.name})`, async () => {
    const { user } = await openApp("#/", size);
    await user.pointer({ keys: "[MouseRight]", target: row("Checkout copy") });
    await user.click(await screen.findByRole("menuitem", { name: "Delete agent and chat" }));
    const dialog = await screen.findByRole("dialog", { name: "Delete Checkout copy?" });
    expect(dialog).toHaveTextContent(MESSAGE);
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    // A live agent stops first: its row says so meanwhile.
    await waitFor(() => expect(within(row("Checkout copy")).getByRole("status", { name: "Deleting" })).toBeInTheDocument());
    await waitFor(rowGone("Checkout copy"));
    await waitFor(() => expect(toast()).toHaveTextContent(/^Deleted Checkout copy$/));
    expect(location.hash).toMatch(/^(#\/)?$/);
    expect(await deletes()).toEqual([{ topic: "t4" }]);
    expect(texts()).not.toContain("/delete");
  });

  test(`a chat's menu asks over the chat and deletes it (${size.name})`, async () => {
    const { user } = await openApp("#/", size);
    await openRow(user, "Product photos");
    const chat = await screen.findByRole("main", { name: "Product photos" });
    await user.click(within(chat).getByRole("button", { name: "More" }));
    await user.click(await screen.findByRole("menuitem", { name: "Delete agent and chat" }));
    const dialog = await screen.findByRole("dialog", { name: "Delete Product photos?" });
    expect(dialog).toHaveTextContent(MESSAGE);
    await user.click(within(dialog).getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(toast()).toHaveTextContent(/^Deleted Product photos$/));
    expect(screen.queryByRole("main", { name: "Product photos" })).toBeNull();
    expect(await deletes()).toEqual([{ topic: "t5" }]);
    expect(texts()).not.toContain("/delete");
  });
}

test("a refusal shows where Delete was chosen and changes nothing", async () => {
  const { user } = await openApp("#/");
  await user.pointer({ keys: "[MouseRight]", target: row("Pantry sync") });
  await user.click(await screen.findByRole("menuitem", { name: "Keep" }));
  await waitFor(() => expect(row("Pantry sync").querySelector(".kept-mark, [aria-label='Kept']")).not.toBeNull());
  await user.pointer({ keys: "[MouseRight]", target: row("Pantry sync") });
  await user.click(await screen.findByRole("menuitem", { name: "Delete agent and chat" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Delete Pantry sync?" })).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(document.querySelector(".toast--error")).toHaveTextContent(/^It is kept; stop keeping it first\. Nothing was deleted\.$/));
  expect(row("Pantry sync")).toBeInTheDocument();
  expect(await deletes()).toEqual([]);
});

test("several chosen chats go with one confirmation; one refused is said with how many went", async () => {
  const { user } = await openApp("#/");
  await user.click(screen.getByRole("button", { name: "Select agents" }));
  await user.click(screen.getByRole("checkbox", { name: "Select Checkout copy" }));
  await user.click(screen.getByRole("checkbox", { name: "Select Release notes" }));
  await user.click(within(screen.getByRole("toolbar", { name: "Selected agents" })).getByRole("button", { name: "Delete" }));
  const dialog = await screen.findByRole("dialog", { name: "Delete 2 Chats?" });
  expect(dialog).toHaveTextContent(SEVERAL);
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(screen.queryByRole("toolbar", { name: "Selected agents" })).toBeNull());
  await waitFor(() => expect(document.querySelector(".toast--error")).toHaveTextContent("Deleted 1 of 2; It is working, asking, or waiting on an approval; wait for it, or interrupt it first. Nothing was deleted."), { timeout: 10_000 });
  await waitFor(rowGone("Checkout copy"));
  expect(row("Release notes")).toBeInTheDocument();
});
