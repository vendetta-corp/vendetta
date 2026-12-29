// A request's answers hold still a moment from when they come to stand where they do: a press on its way was meant for
// what stood there before. A key held down answers nothing, and a key or a word nothing that can't be seen.
import { act, fireEvent } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { type OpenOptions, all, mock, openApp, openPhoto, poll, row, screen, sentFrames, waitFor, within } from "../test/app";

/** How long the answers hold still here: until `settle`, however slow the machine. */
const HOLD = 61_234;
const holds: (() => void)[] = [];
/** Escape again, as a key held down says it. */
const heldEscape = () => void fireEvent.keyDown(document.body, { key: "Escape", code: "Escape", repeat: true });
beforeEach(() => {
  holds.length = 0;
  const later = globalThis.setTimeout;
  vi.spyOn(globalThis, "setTimeout").mockImplementation(((run: () => void, ms?: number, ...rest: unknown[]) => (ms === HOLD ? void holds.push(run) : later(run, ms, ...rest))) as typeof setTimeout);
});
afterEach(() => vi.restoreAllMocks());
/** The moment passes. */
const settle = () => act(() => holds.splice(0).forEach((run) => run()));

const open = async (route: string, options: OpenOptions = {}) => ({ ...(await openApp(route, { answersHold: HOLD, ...options })), presses: sentFrames(["press"]) });
type Open = Awaited<ReturnType<typeof open>>;
const ask = (topic: string, question: string) => mock(`/ask?topic=${topic}&question=${question}`);

/** `button` takes no press now, and takes one once the moment passed. */
async function heldThenPressed({ user, presses }: Pick<Open, "user" | "presses">, button: () => HTMLElement) {
  const before = presses.length;
  await waitFor(() => expect(button()).toHaveAttribute("aria-disabled", "true"));
  await user.click(button());
  settle();
  expect(button()).not.toHaveAttribute("aria-disabled");
  expect(presses).toHaveLength(before);
  await user.click(button());
  await poll(() => presses.length, (n) => expect(n).toBe(before + 1));
}

/** `button` just moved: the first press finds it so and answers nothing, and one after the moment does. */
async function refusedThenPressed({ user, presses }: Pick<Open, "user" | "presses">, button: () => HTMLElement) {
  const before = presses.length;
  await user.click(button());
  expect(button()).toHaveAttribute("aria-disabled", "true");
  settle();
  expect(button()).not.toHaveAttribute("aria-disabled");
  expect(presses).toHaveLength(before);
  await user.click(button());
  await poll(() => presses.length, (n) => expect(n).toBe(before + 1));
}

/** The chats that wait on every screen here: the one whose card stands higher is answered, and the other's moves up. The
 * page has no layout here, so each card stands as far down as its number among them. */
async function lowerMovesUp({ user, presses }: Pick<Open, "user" | "presses">, cards: () => HTMLElement[]): Promise<() => HTMLElement> {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return new DOMRect(0, 100 * cards().findIndex((card) => card.contains(this)), 300, 30);
  });
  const titles = ["Fix the HUD resize", "Release notes"];
  const titled = (title: string) => cards().find((card) => card.getAttribute("aria-label")?.startsWith(title));
  await waitFor(() => expect(titles.every(titled)).toBe(true));
  const [upper, lower] = titles.sort((a, b) => cards().indexOf(titled(a)!) - cards().indexOf(titled(b)!));
  const answer = (title: string) => within(titled(title)!).getAllByRole("button", { name: /^(Allow once|Top right)/ })[0];
  // A card drawn before the other's came moved then.
  await waitFor(() => {
    settle();
    for (const title of titles) expect(answer(title)).not.toHaveAttribute("aria-disabled");
  });
  await user.click(answer(upper));
  await poll(() => presses.length, (n) => expect(n).toBe(1));
  await waitFor(() => expect(titled(upper)).toBeUndefined());
  return () => answer(lower);
}

const homeCards = () => all(".ask-card", screen.getByRole("main", { name: "Home" }));

test("Home: a card just come takes no press at once", async () => {
  const app = await open("#/");
  await heldThenPressed(app, () => screen.getByRole("button", { name: "Top right" }));
});

test("Home: neither does a card's next question", async () => {
  const app = await open("#/");
  const card = () => homeCards().find((el) => el.getAttribute("aria-label")?.startsWith("Fix the HUD resize"))!;
  const first = await waitFor(() => within(card()).getByRole("button", { name: "Top right" }));
  settle();
  await ask("t2", "mods");
  await waitFor(() => expect(first).not.toBeInTheDocument());
  await heldThenPressed(app, () => within(card()).getByRole("button", { name: "Not now" }));
});

test("Home: nor a card that moves up into another's place", async () => {
  const app = await open("#/");
  await refusedThenPressed(app, await lowerMovesUp(app, homeCards));
});

test("Overview: a card's next request takes no press at once", async () => {
  const app = await open("#/p/dashboard/overview");
  const card = () => screen.getByRole("group", { name: "Release notes" });
  const first = await waitFor(() => within(card()).getByRole("button", { name: "Allow once" }));
  settle();
  // One that opens beside it leaves the answers as they are, and comes once they are given.
  await mock("/command-approval?topic=t3");
  await waitFor(() => expect(card()).toHaveTextContent("2 approvals"));
  expect(first).toBeInTheDocument();
  expect(first).not.toHaveAttribute("aria-disabled");
  await app.user.click(first);
  await waitFor(() => expect(card()).toHaveTextContent("deploy.sh"));
  await heldThenPressed(app, () => within(card()).getByRole("button", { name: "Allow once" }));
});

test("Overview: nor does a card that moves up into another's place", async () => {
  const app = await open("#/p/dashboard/overview");
  await refusedThenPressed(app, await lowerMovesUp(app, () => all(".dash-lane:first-of-type .dash-card")));
});

test("Command mode: nor a card that moves up into another's place, by its button", async () => {
  const app = await open("#/");
  act(() => app.store.enterCommand());
  const answers = await lowerMovesUp(app, () => all("[data-testid='priority-card']"));
  await refusedThenPressed(app, answers);
});

const card = (title: string) => all("[data-testid='priority-card']").find((el) => el.getAttribute("aria-label")?.startsWith(title));
const allow = () => fireEvent.keyDown(document.body, { key: "a", code: "KeyA" });
/** Nothing can be seen until it is undone: scrolled away, or under something. */
const hidden = () => vi.spyOn(document, "elementsFromPoint").mockReturnValue([]);
const brought = () => vi.spyOn(HTMLElement.prototype, "scrollIntoView").mock.contexts;
let turns = 0;
/** The owner says `text` in a turn of its own; `meanwhile` comes between its first sound and the words made out. */
async function say(store: Open["store"], text: string, meanwhile?: () => Promise<void>) {
  const turn = ++turns;
  act(() => store.commandLine!.speechBegan(turn));
  await meanwhile?.();
  act(() => void store.commandLine!.intercept(text, turn));
}

test("Command mode: A answers no approval that just took another's place", async () => {
  const { store, presses } = await open("#/");
  act(() => store.enterCommand());
  await waitFor(() => expect(card("Release notes")).toBeDefined());
  settle();
  allow();
  await waitFor(() => expect(card("Release notes")).toBeUndefined());
  await mock("/command-approval?topic=t4");
  await waitFor(() => expect(card("Checkout copy")).toBeDefined());
  allow();
  settle();
  allow();
  await poll(() => presses.map((p) => String(p.data)), (data) => expect(data).toEqual(["a:t3dialog:allow", expect.stringMatching(/^a:t4dialog\d+:allow$/)]));
});

test("Command mode: A brings a card that can't be seen to the screen, and answers it only there", async () => {
  const { store, presses } = await open("#/");
  act(() => store.enterCommand());
  await waitFor(() => expect(card("Release notes")).toBeDefined());
  settle();
  const came = brought();
  const away = hidden();
  // Set aside for the call, it comes back too.
  act(() => store.commandLine!.setAside());
  expect(card("Release notes")).toBeUndefined();
  allow();
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("Read the card, then answer."));
  expect(came).toContain(card("Release notes"));
  away.mockRestore();
  // It just came.
  allow();
  settle();
  expect(presses).toHaveLength(0);
  allow();
  await poll(() => presses.map((p) => p.data), (data) => expect(data).toEqual(["a:t3dialog:allow"]));
});

test("Command mode: a card called to the screen is brought once, not again as the cards come back", async () => {
  const { store } = await open("#/");
  act(() => store.enterCommand());
  await waitFor(() => expect(card("Release notes")).toBeDefined());
  settle();
  const came = brought();
  hidden();
  allow();
  await waitFor(() => expect(came).toContain(card("Release notes")));
  act(() => store.commandLine!.setAside());
  expect(card("Release notes")).toBeUndefined();
  came.length = 0;
  await mock("/command-approval?topic=t4");
  await waitFor(() => expect(card("Checkout copy")).toBeDefined());
  expect(came).not.toContain(card("Release notes"));
});

test("Command mode on a phone: a card set aside and called from under an agent's sheet is brought as it comes back", async () => {
  const { store } = await open("#/", { width: 390, height: 844 });
  act(() => store.enterCommand());
  await waitFor(() => expect(card("Release notes")).toBeDefined());
  act(() => store.commandLine!.setAside());
  act(() => store.lookAt("t3"));
  await waitFor(() => screen.getByTestId("approval-card"));
  settle();
  expect(card("Release notes")).toBeUndefined();
  const came = brought();
  hidden();
  act(() => void store.commandLine!.answerLookedAt(true));
  await waitFor(() => expect(store.command?.lookingAt).toBeUndefined());
  expect(card("Release notes")).toBeDefined();
  expect(came).toContain(card("Release notes"));
});

test("Command mode: a spoken allow counts down on its own card, brought to the screen", async () => {
  const { store, user } = await open("#/");
  act(() => store.enterCommand());
  await mock("/command-approval?topic=t4");
  await waitFor(() => expect(card("Checkout copy")).toBeDefined());
  expect(card("Checkout copy")).toHaveTextContent("or say allow or deny with its name");
  settle();
  const came = brought();
  hidden();
  await say(store, "allow release notes");
  const countdown = () => within(card("Release notes")!).getByRole("status");
  await waitFor(() => expect(countdown()).toHaveTextContent(/^Allowing/));
  expect(came).toEqual([card("Release notes"), countdown()]);
  // Cancel takes a press at once.
  await user.click(within(countdown()).getByRole("button", { name: "Cancel" }));
  expect(store.commandLine!.pending).toBeUndefined();
});

test("Command mode: a spoken allow is not for a request that came after it was said", async () => {
  const { store } = await open("#/");
  act(() => store.enterCommand());
  await waitFor(() => expect(card("Release notes")).toBeDefined());
  settle();
  await say(store, "allow", async () => {
    // Answered by its key, and its agent asks again.
    allow();
    await waitFor(() => expect(card("Release notes")).toBeUndefined());
    await mock("/command-approval?topic=t3");
    await waitFor(() => expect(card("Release notes")).toHaveTextContent("deploy.sh"));
    settle();
  });
  expect(store.commandLine!.pending).toBeUndefined();
  await say(store, "allow");
  expect(store.commandLine!.pending?.allow).toBe(true);
});

test("Command mode on a phone: the line counts down under an agent's sheet, and a card called to the screen closes it", async () => {
  const { store, user } = await open("#/", { width: 390, height: 844 });
  act(() => store.enterCommand());
  await waitFor(() => expect(card("Release notes")).toBeDefined());
  act(() => store.lookAt("t3"));
  await waitFor(() => screen.getByTestId("approval-card"));
  settle();
  const line = () => within(screen.getByRole("region", { name: "Command line" }));
  await say(store, "allow");
  await waitFor(() => expect(line().getByRole("status")).toHaveTextContent(/^Allowing/));
  await user.click(line().getByRole("button", { name: "Cancel" }));
  expect(line().getByRole("status")).not.toHaveTextContent(/^Allowing/);
  expect(store.command?.lookingAt).toBe("t3");
  hidden();
  await say(store, "deny");
  await waitFor(() => expect(store.command?.lookingAt).toBeUndefined());
  expect(within(card("Release notes")!).getByRole("status")).toHaveTextContent(/^Denying/);
});

test("Overview: A opens a request that is cut, and allows it only then, where it can be seen", async () => {
  const cut = vi.spyOn(Element.prototype, "scrollHeight", "get").mockImplementation(function (this: Element) {
    return this.classList.contains("is-ask") && this.textContent.startsWith("Wants to run") ? 200 : 0;
  });
  const { presses } = await open("#/p/dashboard/overview");
  const card = () => screen.getByRole("group", { name: "Release notes" });
  const answers = () => all(".dash-card__answers button", card()).map((el) => el.textContent);
  await waitFor(() => expect(answers()).toEqual(["Show all", "Deny"]));
  act(() => card().focus());
  const came = brought();
  const away = hidden();
  settle();
  allow();
  expect(came).toEqual([card()]);
  away.mockRestore();
  allow();
  await waitFor(() => expect(answers()).toEqual(["Allow once", "Deny"]));
  // It just came.
  allow();
  settle();
  expect(presses).toHaveLength(0);
  allow();
  await poll(() => presses.map((p) => p.data), (data) => expect(data).toEqual(["a:t3dialog:allow"]));
  cut.mockRestore();
});

test("Chat: an approval just come takes no press at once", async () => {
  const app = await open("#/topic/t3");
  await heldThenPressed(app, () => within(screen.getByTestId("approval-card")).getByRole("button", { name: "Allow once" }));
});

test("Chat: nor does the dialog that asks again before a request that can't show whole is allowed", async () => {
  const app = await open("#/topic/t4");
  await mock("/command-approval?topic=t4&call=partial");
  const card = await waitFor(() => screen.getByTestId("approval-card"));
  settle();
  await app.user.click(within(card).getByRole("button", { name: "Allow once" }));
  await heldThenPressed(app, () => within(screen.getByRole("dialog")).getByRole("button", { name: "Allow once" }));
});

test("Chat: a second press on a question's first page answers nothing of its next", async () => {
  const app = await open("#/topic/t9");
  await ask("t9", "release");
  // Its newest page stands last.
  const page = () => all(".question").at(-1)!;
  const option = () => within(page()).getAllByRole("radio")[0];
  await waitFor(() => expect(page()).toHaveTextContent("1 of 2"));
  await heldThenPressed(app, option);
  await waitFor(() => expect(page()).toHaveTextContent("2 of 2"));
  await heldThenPressed(app, option);
});

test("Chat: a shrink above that clamps scrollTop to the end does not swallow the next click", async () => {
  const { store, user, presses } = await open("#/topic/t2");
  const option = await waitFor(() => within(all(".question").at(-1)!).getByRole("radio", { name: /Top right/ }));
  const scroller = document.querySelector<HTMLElement>(".chat__scroll")!;
  let height = 1664;
  let top = 794;
  Object.defineProperty(scroller, "clientHeight", { configurable: true, get: () => 870 });
  Object.defineProperty(scroller, "scrollHeight", { configurable: true, get: () => height });
  Object.defineProperty(scroller, "scrollTop", {
    configurable: true,
    get: () => top,
    set: (value: number) => {
      top = Math.max(0, Math.min(value, height - 870));
    },
  });
  fireEvent.scroll(scroller);
  settle();
  expect(option).not.toHaveAttribute("aria-disabled");
  // Content above shrinks (e.g. a page frame measuring itself) and the browser clamps scrollTop to the new end,
  // leaving the card at the same place on screen. The guard sees the clamp before the next Chat layout pass.
  height = 1454;
  top = 584;
  act(() => void window.dispatchEvent(new Event("resize")));
  act(() => store.setShowThinking(!store.showThinking));
  await user.click(option);
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});

test("Chat: a digit or Ctrl+Enter answers no question it was held down for, nor one just come", async () => {
  const { presses } = await open("#/topic/t2");
  await waitFor(() => expect(all(".question .option__number")).not.toHaveLength(0));
  const press = (repeat: boolean) => {
    fireEvent.keyDown(document.body, { key: "1", code: "Digit1", repeat });
    fireEvent.keyDown(document.body, { key: "Enter", code: "Enter", ctrlKey: true, repeat });
  };
  press(false);
  settle();
  press(true);
  expect(location.hash).toBe("#/topic/t2");
  expect(presses).toHaveLength(0);
  fireEvent.keyDown(document.body, { key: "Enter", code: "Enter", ctrlKey: true });
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});

test("Chat: no digit or Ctrl+Enter answers a question behind a photo", async () => {
  const { user, presses } = await open("#/topic/t2");
  await waitFor(() => expect(all(".question .option__number")).not.toHaveLength(0));
  settle();
  const { openMedia, closeMedia } = await import("../model/viewer");
  act(() => openPhoto(openMedia));
  await screen.findByRole("dialog", { name: "Photos and videos" });
  // The caret still in the empty message box behind it, or nowhere.
  for (const focus of [() => screen.getByRole("textbox", { name: "Message" }).focus(), () => (document.activeElement as HTMLElement).blur()]) {
    act(focus);
    await user.keyboard("1");
    await user.keyboard("{Control>}{Enter}{/Control}");
  }
  expect(presses).toHaveLength(0);
  act(closeMedia);
  await user.keyboard("1");
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});

test("Command mode: a photo over it takes Escape alone, and M only mutes", async () => {
  const { store, user } = await open("#/");
  act(() => store.enterCommand());
  await waitFor(() => expect(store.voiceMode).toBeDefined());
  const { openMedia } = await import("../model/viewer");
  act(() => openPhoto(openMedia));
  await screen.findByRole("dialog", { name: "Photos and videos" });
  // Unseen, it never listens again.
  await user.keyboard("mm");
  expect(store.voiceMode!.phase).toBe("muted");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Photos and videos" })).toBeNull());
  expect(store.command).toBeDefined();
  await user.keyboard("m");
  expect(store.voiceMode!.phase).not.toBe("muted");
  // Held down, once.
  fireEvent.keyDown(document.body, { key: "m", code: "KeyM", repeat: true });
  expect(store.voiceMode!.phase).not.toBe("muted");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(store.command).toBeUndefined());
});

test("Voice mode: Escape that closes a photo or a menu over it ends no talk", async () => {
  const { store, user } = await open("#/tasks");
  act(() => store.startVoiceMode("t4"));
  await waitFor(() => expect(document.querySelector(".voice-panel")).not.toBeNull());
  const { openMedia } = await import("../model/viewer");
  act(() => openPhoto(openMedia));
  await screen.findByRole("dialog", { name: "Photos and videos" });
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Photos and videos" })).toBeNull());
  expect(store.voiceMode).toBeDefined();
  // Held a moment too long, it is still the press that closed the photo.
  heldEscape();
  expect(store.voiceMode).toBeDefined();
  await user.pointer({ keys: "[MouseRight]", target: row("Checkout copy") });
  await screen.findByRole("menu");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  expect(store.voiceMode).toBeDefined();
  await user.keyboard("{Escape}");
  expect(store.voiceMode).toBeUndefined();
});

test("Escape held down closes the photo, and neither the chat behind it nor command mode's column", async () => {
  const { store, user } = await open("#/topic/t4");
  const { openMedia } = await import("../model/viewer");
  const photo = async () => {
    // A press on a photo leaves the message box.
    act(() => (document.activeElement as HTMLElement).blur());
    act(() => openPhoto(openMedia));
    await screen.findByRole("dialog", { name: "Photos and videos" });
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Photos and videos" })).toBeNull());
    heldEscape();
  };
  await photo();
  expect(store.route).toEqual({ kind: "topic", topic: "t4" });
  await user.keyboard("{Escape}");
  await waitFor(() => expect(store.route.kind).toBe("home"));
  act(() => store.enterCommand());
  await waitFor(() => expect(store.voiceMode).toBeDefined());
  act(() => store.lookAt("t4"));
  await photo();
  expect(store.command?.lookingAt).toBe("t4");
  await user.keyboard("{Escape}");
  heldEscape();
  expect(store.command?.lookingAt).toBeUndefined();
  expect(store.command).toBeDefined();
});
