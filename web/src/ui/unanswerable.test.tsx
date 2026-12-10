// A press on a card that can no longer be answered fails saying why, and the card says it in place
// of its buttons: an approval whose agent restarted, a question whose agent exited (a message answers
// it now). The mock refuses every press so with `/unanswerable?reason=`.
import { expect, test } from "vitest";
import { mock, openApp, screen, waitFor, within } from "../test/app";

const toast = () => document.querySelector(".toast");

test("an approval whose agent restarted fails saying so, and its card says it", async () => {
  const { user } = await openApp("#/topic/t3", { width: 1280, height: 900 });
  // After `openApp`, which resets the mock.
  await mock("/unanswerable?reason=restarted");
  const chat = within(document.querySelector<HTMLElement>(".chat__column")!);
  await user.click(within(await chat.findByTestId("approval-card")).getByRole("button", { name: "Allow once" }));
  await waitFor(() => expect(toast()).toHaveTextContent("The agent restarted, so this can no longer be answered. Nothing was sent."));
  // Nothing was sent: the toast warns, never a success's tick.
  expect(toast()).toHaveClass("toast--warning");
  await waitFor(() => expect(chat.queryByTestId("approval-card")).toBeNull());
  const ended = chat.getAllByTestId("approval-settled").at(-1)!;
  expect(ended.querySelector(".approval-card__line")).toHaveTextContent(/^ClosedBash · Push the release notes$/);
  expect(within(ended).getByTestId("answerable-note")).toHaveTextContent(/^No longer answerable: the agent restarted\.$/);
});

test("a question whose agent exited fails saying a message answers it, and its card says so", async () => {
  const { user } = await openApp("#/topic/t2", { width: 1280, height: 900 });
  await mock("/unanswerable?reason=exited");
  const card = document.querySelector<HTMLElement>(".question")!;
  await user.click(within(card).getByRole("radio", { name: /Top right/ }));
  await waitFor(() =>
    expect(toast()).toHaveTextContent("The agent exited, so this can no longer be answered here. Send a message to continue its conversation. Nothing was sent."),
  );
  expect(toast()).toHaveClass("toast--warning");
  await waitFor(() => expect(document.querySelector(".question")).toBeNull());
  expect(within(document.querySelector<HTMLElement>(".asked")!).getByTestId("answerable-note")).toHaveTextContent(/^The agent exited\. Send a message to continue its conversation\.$/);
});
