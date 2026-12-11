// Pictures the pictures plugin drew: a row shows one with its state at the corner, a
// manager keeps its team mark, a hand-set picture wins, and only a hand-set one is removed.
import { expect, test } from "vitest";
import { agentsSent, all, go, openApp, row, screen, waitFor, within } from "../test/app";

const mark = (title: string) => row(title).querySelector<HTMLElement>(".q-mark")!;

test("a drawn picture shows in its row with the state at its corner; a manager keeps its team mark", async () => {
  await openApp("#/");
  // A member with a drawn picture: the image, the state at its bottom right.
  await waitFor(() => expect(mark("Web client parity").querySelector("img.avatar__image")).not.toBeNull());
  expect(mark("Web client parity")).toHaveClass("chat-mark", "has-picture");
  expect(mark("Web client parity").querySelector(".q-mark__state .state-dot")).not.toBeNull();
  // A manager's drawn picture never replaces its team mark.
  expect(mark("Fix the HUD resize")).toHaveClass("manager-mark");
  expect(mark("Fix the HUD resize").querySelector("img")).toBeNull();
  // Without a picture, the state alone.
  expect(mark("Checkout copy")).toHaveClass("is-plain");
  expect(mark("Checkout copy").querySelector("img")).toBeNull();
});

test("the chat picture dialog previews a drawn picture and offers no Remove; a hand-set one wins over a manager's mark", async () => {
  const { user } = await openApp("#/topic/t1");
  const chat = within(screen.getByRole("main", { name: "Web client parity" }));
  await waitFor(() => expect(document.querySelector(".chat__head .chat-mark img.avatar__image")).not.toBeNull());
  await user.click(chat.getByRole("button", { name: "More" }));
  await user.click(await screen.findByRole("menuitem", { name: "Change picture…" }));
  const dialog = within(await screen.findByRole("dialog", { name: "Chat picture" }));
  await waitFor(() => expect(document.querySelector(".picture__preview img.avatar__image")).not.toBeNull());
  expect(dialog.queryByRole("button", { name: "Remove picture" })).toBeNull();
  await user.click(dialog.getByRole("button", { name: "Cancel" }));

  // On a manager, the drawn picture stays out of the header too; the owner's emoji shows everywhere.
  go("#/topic/t2");
  const again = user;
  const lead = within(await screen.findByRole("main", { name: "Fix the HUD resize" }));
  await waitFor(() => expect(document.querySelector(".chat__head .chat-mark")).not.toBeNull());
  expect(document.querySelector(".chat__head .chat-mark img")).toBeNull();
  await again.click(lead.getByRole("button", { name: "More" }));
  await again.click(await screen.findByRole("menuitem", { name: "Change picture…" }));
  const picker = within(await screen.findByRole("dialog", { name: "Chat picture" }));
  await again.click(picker.getByRole("button", { name: "🦊" }));
  await waitFor(() => expect(agentsSent("avatar").at(-1)).toMatchObject({ topic: "t2", emoji: "🦊" }));
  await waitFor(() => expect(mark("Fix the HUD resize").querySelector(".avatar__emoji")).toHaveTextContent("🦊"));
  // The topic event can show the pick before its reply closes the dialog; More is reachable once it has.
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Chat picture" })).toBeNull());
  expect(mark("Fix the HUD resize")).not.toHaveClass("manager-mark");
  await again.click(lead.getByRole("button", { name: "More" }));
  await again.click(await screen.findByRole("menuitem", { name: "Change picture…" }));
  expect(within(await screen.findByRole("dialog", { name: "Chat picture" })).getByRole("button", { name: "Remove picture" })).toBeInTheDocument();
});

test("in Simple, which has no teams, a manager shows its drawn picture in its row and its chat", async () => {
  await openApp("#/topic/t2", { prefs: { simple: "true" } });
  await waitFor(() => expect(mark("Fix the HUD resize").querySelector("img.avatar__image")).not.toBeNull());
  await waitFor(() => expect(document.querySelector(".chat__head .chat-mark img.avatar__image")).not.toBeNull());
});

test("history rows show their pictures as chat rows do: the drawn one of a chat-less conversation, a manager's team mark", async () => {
  const { user } = await openApp("#/");
  await user.click(await screen.findByRole("radio", { name: "History" }));
  const history = (title: string) => all(".sidebar .row--history").find((el) => el.querySelector(".row__title")?.textContent === title)?.querySelector<HTMLElement>(".q-mark");
  // Exited, without a chat: the picture history gives, the state at its corner.
  await waitFor(() => expect(history("Personal coach")).toBeDefined());
  await waitFor(() => expect(history("Personal coach")?.querySelector("img.avatar__image")).not.toBeNull());
  expect(history("Personal coach")).toHaveClass("chat-mark", "has-picture");
  expect(history("Personal coach")?.querySelector(".q-mark__state .state-dot")).not.toBeNull();
  // A live member: its chat's drawn picture.
  await waitFor(() => expect(history("Web client parity")?.querySelector("img.avatar__image")).not.toBeNull());
  // A live manager keeps its team mark over its drawn picture.
  expect(history("Fix the HUD resize")).toHaveClass("manager-mark");
  expect(history("Fix the HUD resize")?.querySelector("img")).toBeNull();
  // None at all: the state alone.
  expect(history("Old pricing experiment")).toHaveClass("is-plain");
});
