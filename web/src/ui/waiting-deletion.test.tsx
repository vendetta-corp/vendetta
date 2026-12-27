// A chat deleted while its computer is off stays, says what it waits for, and is taken back; one its computer kept says why.
import { expect, test } from "vitest";
import { agentsSent, chatTitle, mock, openApp, row, screen, waitFor, within } from "../test/app";

const off = { before: async () => void (await mock("/fleet?on"), await mock("/on-workers?vm=t5"), await mock("/fleet?vm=unreachable")) };
const chat = () => within(screen.getByRole("main", { name: "Product photos" }));
const note = (text: string) => waitFor(() => {
  const line = chat().getAllByRole("status").find((el) => el.textContent?.includes(text));
  expect(line).toBeTruthy();
  return line!;
});
const toast = (text: string | RegExp) => waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(text));

test("deleted while its computer is off, a chat waits for it and is taken back", async () => {
  const { user } = await openApp("#/topic/t5", off);
  await user.click(await waitFor(() => chatTitle("Product photos")));
  await user.click(await screen.findByRole("menuitem", { name: "Delete agent and chat…" }));
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }));
  await toast("Product photos will be deleted when vm is back");
  const line = await note("Will be deleted when vm is back");
  expect(chat().queryByRole("textbox", { name: "Message" })).toBeNull();
  expect(within(row("Product photos")).getByRole("img", { name: "Will be deleted when vm is back" })).toBeInTheDocument();
  await user.click(within(line).getByRole("button", { name: "Take back" }));
  await toast("Product photos stays");
  expect([...agentsSent("take_back_deletion")]).toEqual([{ topic: "t5" }]);
  await waitFor(() => expect(within(row("Product photos")).queryByRole("img", { name: /Will be deleted/ })).toBeNull());
  expect(chat().queryByText("Will be deleted when vm is back")).toBeNull();
});

test("a chat its computer kept says why above the message box, until OK", async () => {
  const { user } = await openApp("#/topic/t5");
  await mock("/deletion?topic=t5&state=sent");
  const sent = await note("vm is deleting it");
  expect(within(sent).queryByRole("button")).toBeNull();
  await mock(`/deletion?topic=t5&state=refused&reason=${encodeURIComponent("It is kept; stop keeping it first")}`);
  const line = await note("Not deleted: it is kept; stop keeping it first");
  expect(chat().getByRole("textbox", { name: "Message" })).toBeInTheDocument();
  await user.click(within(line).getByRole("button", { name: "OK" }));
  await waitFor(() => expect(chat().queryByText(/^Not deleted/)).toBeNull());
  expect(chat().getByRole("textbox", { name: "Message" })).toBeInTheDocument();
});
