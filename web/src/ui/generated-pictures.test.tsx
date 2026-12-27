// Pictures the pictures plugin drew: a chat's row, header and info window show one beside its state, and only a hand-set one is removed.
import { expect, test } from "vitest";
import { agentsSent, all, chatTitle, go, MOCK, mock, openApp, row, screen, sentFrames, showHistory, waitFor, within } from "../test/app";

test("a list row shows its state, then its picture before its title, and nothing in a missing picture's place", async () => {
  await openApp("#/");
  await waitFor(() => expect(row("Web client parity").querySelector(".row__glyph .state-dot.tone-live")).not.toBeNull());
  expect(row("Fix the HUD resize").querySelector(".row__glyph .state-dot.tone-ask")).not.toBeNull();
  expect(row("Checkout copy").querySelector(".row__glyph .state-dot.tone-ready")).not.toBeNull();
  await waitFor(() => expect(row("Web client parity").querySelector(".row__top > .chat-picture img")).not.toBeNull());
  expect(row("Checkout copy").querySelector(".row__top")!.firstElementChild).toHaveClass("row__title");
});

test("the chat picture dialog previews a drawn picture and offers no Remove; a manager's header draws its own beside its state", async () => {
  const { user } = await openApp("#/topic/t1");
  await waitFor(() => expect(document.querySelector(".chat__head .chat-picture img.avatar__image")).not.toBeNull());
  await user.click(chatTitle("Web client parity"));
  await user.click(await screen.findByRole("menuitem", { name: "Change picture…" }));
  const dialog = within(await screen.findByRole("dialog", { name: "Chat picture" }));
  await waitFor(() => expect(document.querySelector(".picture__preview img.avatar__image")).not.toBeNull());
  expect(dialog.queryByRole("button", { name: "Remove picture" })).toBeNull();
  await user.click(dialog.getByRole("button", { name: "Cancel" }));

  // On a manager, the header draws its picture beside its state; the owner's emoji shows everywhere.
  go("#/topic/t2");
  const again = user;
  await screen.findByRole("main", { name: "Fix the HUD resize" });
  await waitFor(() => expect(document.querySelector(".chat__head .chat-picture img.avatar__image")).not.toBeNull());
  expect(document.querySelector(".chat__head .state-dot.tone-ask")).not.toBeNull();
  await again.click(chatTitle("Fix the HUD resize"));
  await again.click(await screen.findByRole("menuitem", { name: "Change picture…" }));
  const picker = within(await screen.findByRole("dialog", { name: "Chat picture" }));
  await again.click(picker.getByRole("button", { name: "🦊" }));
  await waitFor(() => expect(agentsSent("avatar").at(-1)).toMatchObject({ topic: "t2", emoji: "🦊" }));
  // The topic event can show the pick before its reply closes the dialog; the title is reachable once it has.
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Chat picture" })).toBeNull());
  await waitFor(() => expect(document.querySelector(".chat__head .chat-picture")).toHaveTextContent("🦊"));
  await again.click(chatTitle("Fix the HUD resize"));
  await again.click(await screen.findByRole("menuitem", { name: "Change picture…" }));
  expect(within(await screen.findByRole("dialog", { name: "Chat picture" })).getByRole("button", { name: "Remove picture" })).toBeInTheDocument();
});

test("in Simple, which has no teams, a manager shows its drawn picture in its chat", async () => {
  await openApp("#/topic/t2", { prefs: { simple: "true" } });
  await waitFor(() => expect(document.querySelector(".chat__head .chat-picture img.avatar__image")).not.toBeNull());
});

test("history rows show their pictures as chat rows do, beside their state: a chat-less conversation's too, and none for one without", async () => {
  const { user } = await openApp("#/");
  await showHistory(user);
  const history = (title: string) => all(".sidebar .row--history").find((el) => el.querySelector(".row__title")?.textContent === title);
  const picture = (title: string) => history(title)?.querySelector(".chat-picture img.avatar__image") ?? null;
  // Exited, without a chat: the picture history gives, beside its grey state.
  await waitFor(() => expect(picture("Personal coach")).not.toBeNull());
  expect(history("Personal coach")?.querySelector(".row__glyph .state-dot.tone-quiet")).not.toBeNull();
  // A live member and a live manager: their chats' drawn pictures.
  await waitFor(() => expect(picture("Web client parity")).not.toBeNull());
  await waitFor(() => expect(picture("Fix the HUD resize")).not.toBeNull());
  expect(history("Fix the HUD resize")?.querySelector(".row__glyph .state-dot.tone-ask")).not.toBeNull();
  expect(history("Old pricing experiment")?.querySelector(".chat-picture")).toBeNull();
  expect(history("Old pricing experiment")?.querySelector(".row__glyph .state-dot.tone-quiet")).not.toBeNull();
});

test("a picture whose fetches fail stays failed across chat changes until reconnect", async () => {
  await openApp("#/topic/t1", { before: () => mock("/pictures-withheld?on=1") });
  const picture = () => document.querySelector(".chat__head .chat-picture img.avatar__image");
  // Each drawn picture is asked three times, then given up.
  const asked = () => {
    const counts = new Map<string, number>();
    for (const frame of sentFrames(["fetch"])) if (typeof frame.blob === "string" && frame.blob.startsWith("gen-")) counts.set(frame.blob, (counts.get(frame.blob) ?? 0) + 1);
    return counts;
  };
  await waitFor(() => expect(asked().size && Math.min(...asked().values())).toBeGreaterThanOrEqual(3));
  expect(picture()).toBeNull();
  const afterGiveUp = new Map(asked());
  await mock("/pictures-withheld?on=0");
  // Ordinary chat changes do not re-request failed pictures or flicker them.
  await fetch(`${MOCK}/live`, { method: "POST", body: JSON.stringify({ topic: "t2", pins: [{ page: "plan-1", title: "Plan", blob: "page-plan-1" }] }) });
  await waitFor(() => expect(row("Fix the HUD resize")).toBeTruthy());
  expect(asked()).toEqual(afterGiveUp);
  expect(picture()).toBeNull();
  // On reconnect (new welcome), failed pictures are fetched again and show.
  await mock("/restart");
  await waitFor(() => expect(picture()).not.toBeNull());
});

test("a picture given up on is offered again after a pause, then after a longer one, without a reconnect", async () => {
  const testing = globalThis as unknown as { VENDETTA_TEST?: Record<string, unknown> };
  testing.VENDETTA_TEST = { FETCH_AGAIN_MS: 200, FETCH_RETRY_MS: 50 };
  try {
    await openApp("#/topic/t1", { before: () => mock("/pictures-withheld?on=1") });
    const picture = () => document.querySelector(".chat__head .chat-picture img.avatar__image");
    const fewest = () => {
      const counts = new Map<string, number>();
      for (const frame of sentFrames(["fetch"])) if (typeof frame.blob === "string" && frame.blob.startsWith("gen-")) counts.set(frame.blob, (counts.get(frame.blob) ?? 0) + 1);
      return counts.size ? Math.min(...counts.values()) : 0;
    };
    // Given up after three asks, each is asked again after the first pause.
    await waitFor(() => expect(fewest()).toBeGreaterThan(3));
    expect(picture()).toBeNull();
    // Once Vendetta has it again, the second pause's asks show it on the same connection.
    await mock("/pictures-withheld?on=0");
    await waitFor(() => expect(picture()).not.toBeNull());
  } finally {
    delete testing.VENDETTA_TEST;
  }
});
