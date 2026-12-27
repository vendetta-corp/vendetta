// An exited chat whose conversation can't continue says why in place of the composer, with Delete.
import { expect, test } from "vitest";
import { chatTitle, go, mock, openApp, row, screen, waitFor, within } from "../test/app";

test("a chat that can't continue says why before anything is written, and offers Delete", async () => {
  const { user } = await openApp("#/topic/t8");
  const chat = within(screen.getByRole("main", { name: "Health check" }));
  expect(chat.getByRole("textbox", { name: "Message" })).toBeInTheDocument();
  await mock("/ended?topic=t8");
  const line = await waitFor(() => {
    const said = chat.getAllByRole("status").find((el) => el.textContent?.includes("its saved conversation is gone"));
    expect(said).toBeTruthy();
    return said!;
  });
  expect(chat.queryByRole("textbox", { name: "Message" })).toBeNull();
  await user.click(within(line).getByRole("button", { name: "Delete" }));
  const dialog = await screen.findByRole("dialog");
  expect(dialog).toHaveTextContent("Delete Health check?");
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(screen.queryByRole("main", { name: "Health check" })).toBeNull());
});

test("a chat that can't continue hears nobody: a voice link says so, its menu offers no voice mode and its row no voice note", async () => {
  const { user, store } = await openApp("#/");
  const note = () => within(row("Health check")).queryByRole("button", { name: "Voice note to Health check" });
  expect(note()).not.toBeNull();
  await mock("/ended?topic=t8");
  await waitFor(() => expect(store.state.topics.t8.ended).toBeTruthy());
  await waitFor(() => expect(note()).toBeNull());
  go("#/voice/t8");
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Health check can't hear you now$/));
  expect(store.voiceMode).toBeUndefined();
  await screen.findByRole("main", { name: "Health check" });
  await user.click(chatTitle("Health check"));
  await screen.findByRole("menuitem", { name: "Delete agent and chat…" });
  expect(screen.queryByRole("menuitem", { name: /voice/i })).toBeNull();
});
