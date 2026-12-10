// An exited chat whose conversation can't continue says why in place of the composer, with Delete.
import { expect, test } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

test("a chat that can't continue says why before anything is written, and offers Delete", async () => {
  const { user } = await openApp("#/topic/t8");
  const chat = within(screen.getByRole("main", { name: "Health check" }));
  expect(chat.getByRole("textbox", { name: "Message" })).toBeInTheDocument();
  await mock("/ended?topic=t8");
  const line = await waitFor(() => chat.getAllByRole("status").find((el) => el.textContent?.includes("its saved conversation is gone"))!);
  expect(line).toBeTruthy();
  expect(chat.queryByRole("textbox", { name: "Message" })).toBeNull();
  await user.click(within(line).getByRole("button", { name: "Delete" }));
  const dialog = await screen.findByRole("dialog");
  expect(dialog).toHaveTextContent("Delete Health check?");
  await user.click(within(dialog).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(screen.queryByRole("main", { name: "Health check" })).toBeNull());
});
