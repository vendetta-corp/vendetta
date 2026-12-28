// A chat the message log has nothing of says why, never that it has no messages.
import { expect, test } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

const SAYS: [string, string][] = [
  ["loading", "Loading history"],
  ["unsaved", "This chat's history isn't saved yet"],
  ["away", "This chat's history can't be known while its computer is away"],
  ["missing", "History not found"],
  ["unreadable", "This chat's history can't be read"],
  ["unconnected", "Not connected to its agent"],
];

test("a chat the log lacks says why, never that it is empty, and nothing once it is there", async () => {
  await openApp("#/topic/t10");
  const chat = within(screen.getByRole("main", { name: "Watering plan" }));
  for (const [state, words] of SAYS) {
    await mock(`/history?topic=t10&state=${state}`);
    await chat.findByText(words);
    expect(chat.queryByText("No messages yet")).toBeNull();
  }
  await mock("/history?topic=t10");
  await waitFor(() => expect(chat.queryByTestId("chat-history")).toBeNull());
});

test("a chat with some messages says it below them, but not that its history is gone", async () => {
  await openApp("#/topic/t8");
  const chat = within(screen.getByRole("main", { name: "Health check" }));
  const first = await chat.findByText("Check the cluster and report anything unusual.");
  await mock("/history?topic=t8&state=unsaved");
  const block = await chat.findByTestId("chat-history");
  await within(block).findByText("This chat's history isn't saved yet");
  // Below them, where the chat opens.
  expect(block.compareDocumentPosition(first) & Node.DOCUMENT_POSITION_PRECEDING).toBeTruthy();
  await mock("/history?topic=t8&state=missing");
  await waitFor(() => expect(chat.queryByTestId("chat-history")).toBeNull());
});

test("a chat's preview never says that one the log lacks has no messages", async () => {
  const { user } = await openApp();
  await user.click(await screen.findByRole("button", { name: "Actions for Watering plan" }));
  const preview = within(await screen.findByLabelText("Preview of Watering plan"));
  expect(preview.getByText("This chat's history isn't saved yet.")).toBeInTheDocument();
  expect(preview.queryByText(/No messages yet/)).toBeNull();
});
