// A chat whose history could not be read says so with Retry, never that it has no messages; Retry reads it.
import { expect, test } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

test("a chat whose history failed to load offers Retry, which brings its messages", async () => {
  const { user } = await openApp("#/topic/t10");
  const chat = within(screen.getByRole("main", { name: "Watering plan" }));
  await chat.findByText("Couldn't load this chat's history");
  const retry = chat.getByRole("button", { name: "Retry" });
  expect(chat.queryByText("No messages yet")).toBeNull();
  // Read again, slowly enough to see it.
  await mock("/history?ms=1500");
  await user.click(retry);
  await within(await chat.findByTestId("chat-history")).findByText("Loading history");
  expect(chat.queryByRole("button", { name: "Retry" })).toBeNull();
  await chat.findByText("Water the tomatoes and peppers at 6:00 each day, and the herbs every other day.", {}, { timeout: 10_000 });
  expect(chat.getByText("Plan the garden's watering for the heat this week.")).toBeInTheDocument();
  await waitFor(() => expect(chat.queryByTestId("chat-history")).toBeNull());
  expect(chat.queryByText("No messages yet")).toBeNull();
});

test("a chat with some messages shows a failed history below them, and again when Retry fails", async () => {
  const { user } = await openApp("#/topic/t8");
  const chat = within(screen.getByRole("main", { name: "Health check" }));
  const first = await chat.findByText("Check the cluster and report anything unusual.");
  await mock("/history?topic=t8&state=failed&ms=1500&fails");
  const block = await chat.findByTestId("chat-history");
  await within(block).findByText("Couldn't load this chat's history");
  // Below them, where the chat opens.
  expect(block.compareDocumentPosition(first) & Node.DOCUMENT_POSITION_PRECEDING).toBeTruthy();
  await user.click(within(block).getByRole("button", { name: "Retry" }));
  await within(chat.getByTestId("chat-history")).findByText("Loading history");
  expect(within(chat.getByTestId("chat-history")).queryByRole("button", { name: "Retry" })).toBeNull();
  await within(chat.getByTestId("chat-history")).findByText("Couldn't load this chat's history", {}, { timeout: 10_000 });
  await within(chat.getByTestId("chat-history")).findByRole("button", { name: "Retry" });
  expect(chat.getByText("Check the cluster and report anything unusual.")).toBeInTheDocument();
});

test("a chat's preview never says an unread one has no messages", async () => {
  const { user } = await openApp();
  await user.click(await screen.findByRole("button", { name: "Actions for Watering plan" }));
  const preview = within(await screen.findByLabelText("Preview of Watering plan"));
  expect(preview.getByText("Couldn't load this chat's history.")).toBeInTheDocument();
  expect(preview.queryByText(/No messages yet/)).toBeNull();
});

test("a chat without its agent, or whose history is gone, says which, never that it is empty", async () => {
  await openApp("#/topic/t10");
  const chat = within(screen.getByRole("main", { name: "Watering plan" }));
  for (const [state, words] of [["unconnected", "Not connected to its agent"], ["missing", "History not found"]]) {
    await mock(`/history?topic=t10&state=${state}`);
    await chat.findByText(words);
    expect(chat.queryByRole("button", { name: "Retry" })).toBeNull();
    expect(chat.queryByText("No messages yet")).toBeNull();
  }
});
