// Cancel on a prompt waiting for the agent: it is taken back, marked Cancelled, and never sent.
import { expect, test } from "vitest";
import { all, mock, openApp, screen, sentFrames, waitFor, within } from "../test/app";

const composer = () => screen.getByRole("textbox", { name: "Message" });
const mine = (text: string) => all(".message--owner").find((el) => el.textContent?.includes(text));
const agentSaid = (text: string) => all(".message--agent").some((el) => el.textContent?.includes(text));
const chat = () => screen.getByRole("main", { name: "Checkout copy" });
const toast = () => document.querySelector(".toast");
/** A held turn's next stage, once it is parked (mock/chat.ts `turnHold`). */
async function nextStep() {
  await waitFor(async () => expect(JSON.parse(await mock("/turn-hold")).held).toBe(1));
  await mock("/turn-hold?go");
}

test("Cancel on a prompt waiting mid-turn takes it back before the agent has it", async () => {
  const presses = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t4");
  // The turn ends only once the prompt is cancelled.
  await mock("/turn-hold");
  await user.type(composer(), "Start on the copy");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(chat().querySelector(".strip")).not.toBeNull());
  await user.type(composer(), "Actually, make it longer");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(mine("Actually, make it longer")?.querySelector(".receipt")).toHaveTextContent("Queued"));
  // Its card on the message box: Send now, then Cancel.
  await waitFor(() => expect(all(".queued__actions button", chat()).map((el) => el.textContent)).toEqual(["Send now", "Cancel"]));
  const cancel = within(chat()).getByTestId("cancel-waiting");
  expect(cancel).toHaveAttribute("title", "Takes it back; it is never sent");
  await user.click(cancel);
  await waitFor(() => expect(toast()).toHaveTextContent("Cancelled. It will not be sent."));
  expect(presses.at(-1)).toMatchObject({ data: "n:cancel", topic: "t4" });
  await waitFor(() => expect(mine("Actually, make it longer")!.querySelector(".receipt")).toHaveTextContent(/^Cancelled$/));
  const cancelled = mine("Actually, make it longer")!;
  expect(all(".receipt svg", cancelled)).toHaveLength(1);
  expect(cancelled.querySelector(".receipt--dropped")).toBeNull();
  expect(cancelled.querySelector(".receipt__resend")).toBeNull();
  // The turn ends and nothing waited for it.
  await nextStep();
  await nextStep();
  await waitFor(() => expect(agentSaid("Here is my answer to Start on the copy")).toBe(true));
  await waitFor(() => expect(chat().querySelector(".strip")).toBeNull());
  expect(agentSaid("Here is my answer to Actually, make it longer")).toBe(false);
  // No Resend in its menu.
  await user.pointer({ keys: "[MouseRight]", target: cancelled.querySelector(".bubble")! });
  expect(await screen.findByRole("menuitem", { name: "Copy text" })).toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: "Resend" })).toBeNull();
});

test("Send now shows for an agent without a terminal, whatever its harness does in one", async () => {
  const { user } = await openApp("#/topic/t5");
  const photos = () => screen.getByRole("main", { name: "Product photos" });
  const actions = () => all(".queued__actions button", photos()).map((el) => el.textContent);
  await mock("/turn-hold");
  await mock("/headless?topic=t5");
  await user.type(composer(), "Start on the photos");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(photos().querySelector(".strip")).not.toBeNull());
  await user.type(composer(), "The red one first");
  await user.keyboard("{Enter}");
  await waitFor(() => expect(actions()).toContain("Send now"));
});

test("Cancel shows only while Vendetta can keep the prompt, waits for the answer, and a late press says it already went", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.type(composer(), "A plain prompt");
  await user.keyboard("{Enter}");
  const receipt = () => mine("A plain prompt")?.querySelector(".receipt");
  await waitFor(() => expect(receipt()).toHaveTextContent(/^Read$/));
  await waitFor(() => expect(agentSaid("Here is my answer to A plain prompt")).toBe(true));
  // The worker reports it waiting, then cancellable: Cancel shows only for the second, with no Send now while the agent is idle.
  await mock("/receipt?topic=t4&receipt=waiting");
  await waitFor(() => expect(receipt()).toHaveTextContent("Queued"));
  expect(within(chat()).queryByTestId("cancel-waiting")).toBeNull();
  await mock("/receipt?topic=t4&receipt=waiting&cancellable");
  const cancel = await within(chat()).findByTestId("cancel-waiting");
  expect(cancel).toBeEnabled();
  expect(within(chat()).queryByRole("button", { name: "Send now" })).toBeNull();
  // Pressed, it stays disabled until the answer; the agent took it first.
  await mock("/delay?request=press&ms=1500");
  await user.click(cancel);
  await waitFor(() => expect(within(chat()).getByTestId("cancel-waiting")).toBeDisabled());
  await mock("/receipt?topic=t4&receipt=read");
  await waitFor(() => expect(receipt()).toHaveTextContent(/^Read$/));
  await waitFor(() => expect(toast()).toHaveTextContent("It already went to the agent."));
});

test("a prompt that waited over a restart keeps its card only while Vendetta still follows it", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.type(composer(), "Sent before the restart");
  await user.keyboard("{Enter}");
  const receipt = () => mine("Sent before the restart")?.querySelector(".receipt");
  await waitFor(() => expect(receipt()).toHaveTextContent(/^Read$/));
  await waitFor(() => expect(agentSaid("Here is my answer to Sent before the restart")).toBe(true));
  await mock("/receipt?topic=t4&receipt=waiting&cancellable");
  await waitFor(() => expect(all(".queued__card", chat())).toHaveLength(1));
  // Vendetta forgot the message, but its router still follows it by its ID.
  const hellos = sentFrames(["hello"]);
  const restarted = async (query: string) => {
    const before = hellos.length;
    await mock(`/restart?forget=t4${query}`);
    await waitFor(() => expect(hellos.length).toBeGreaterThan(before));
  };
  await restarted("&follow");
  await waitFor(() => expect(within(chat()).getByTestId("cancel-waiting")).toBeEnabled());
  expect(receipt()).toHaveTextContent("Queued");
  // Nobody follows it: no card, no count, and no word on its delivery.
  await restarted("");
  await waitFor(() => expect(all(".queued__card", chat())).toHaveLength(0));
  expect(mine("Sent before the restart")).toBeDefined();
  expect(receipt()).toBeNull();
});
