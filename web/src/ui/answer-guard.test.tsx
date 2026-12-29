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

/** Opens `t2`'s question at the end of a scrolled chat, with layout the test drives (`scrollHeight`, `clientHeight`, `scrollTop`, and the card's `y` on screen). */
async function scrolledQuestion() {
  const app = await open("#/topic/t2");
  const scroller = await waitFor(() => {
    const el = document.querySelector<HTMLElement>(".chat__scroll");
    expect(el).not.toBeNull();
    return el!;
  });
  const card = () => document.querySelector<HTMLElement>(".question")!;
  await waitFor(() => expect(card()).not.toBeNull());
  const option = () => within(card()).getByRole("radio", { name: /Top right/ });

  const state = { scrollHeight: 1200, clientHeight: 500, scrollTop: 700, cardY: 400 };
  Object.defineProperties(scroller, {
    scrollHeight: { configurable: true, get: () => state.scrollHeight },
    clientHeight: { configurable: true, get: () => state.clientHeight },
    scrollTop: {
      configurable: true,
      get: () => state.scrollTop,
      set: (value: number) => {
        state.scrollTop = Math.max(0, Math.min(value, Math.max(0, state.scrollHeight - state.clientHeight)));
      },
    },
  });
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    if (this === scroller) return new DOMRect(0, 0, 800, state.clientHeight);
    const current = card();
    if (current && (this === current || current.contains(this))) return new DOMRect(0, state.cardY, 600, 100);
    return new DOMRect(0, 0, 0, 0);
  });

  const nextFrame = () => act(() => new Promise<void>((done) => requestAnimationFrame(() => done())));

  // Record the initial scrolled position in both the guard and the chat, then clear the initial hold.
  fireEvent.scroll(scroller);
  await nextFrame();
  settle();
  expect(option()).not.toHaveAttribute("aria-disabled");

  /** Re-renders Chat so `useChatScroll`'s layout effect runs without changing `t2`'s question card. */
  const rerenderChat = () => act(() => app.store.setShowThinking(!app.store.showThinking));

  return { ...app, scroller, option, state, rerenderChat, nextFrame };
}

test("Chat: a clamp from something shrinking above holds nothing when the guard looks first and the chat after", async () => {
  const { user, presses, option, state, rerenderChat, nextFrame } = await scrolledQuestion();
  // Content above shrinks by 200 px; browser clamps scrollTop 700 -> 500; card stays at y = 400.
  state.scrollHeight = 1000;
  state.scrollTop = 500;
  // Guard looks first (without chat's onScroll), then chat's layout effect runs.
  fireEvent(window, new Event("resize"));
  await nextFrame();
  rerenderChat();
  await user.click(option());
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});

test("Chat: a clamp from something shrinking above holds nothing when the chat looks first and the guard after", async () => {
  const { user, presses, option, state, rerenderChat, nextFrame } = await scrolledQuestion();
  // Above shrinks by 200 px (room 700 -> 500, clamp -200) and the reader scrolls up 50 px in the same frame
  // (scrollTop -> 450, cardY 400 -> 450): cardY moves on screen, so counting the clamp twice would hold it.
  state.scrollHeight = 1000;
  state.scrollTop = 450;
  state.cardY = 450;
  // Chat's layout effect runs first, then the guard looks.
  rerenderChat();
  fireEvent(window, new Event("resize"));
  await nextFrame();
  expect(option()).not.toHaveAttribute("aria-disabled");
  await user.click(option());
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});

test("Chat: a card that slides down on a clamp is still held when the chat shrinks and grows again before anybody looks", async () => {
  const app = await scrolledQuestion();
  // Lower content disappears (1200 -> 1000, browser clamps scrollTop 700 -> 500, card slides down 400 -> 600),
  // then something grows by 50 px (1000 -> 1050, room = 550 > scrollTop = 500) before anyone looks.
  app.state.scrollHeight = 1050;
  app.state.scrollTop = 500;
  app.state.cardY = 600;
  await refusedThenPressed(app, app.option);
});

test("Chat: a card that really moves when the browser clamps scrollTop is held", async () => {
  const app = await scrolledQuestion();
  app.state.scrollHeight = 1000;
  app.state.scrollTop = 500;
  app.state.cardY = 600;
  await refusedThenPressed(app, app.option);
});

test("Chat: the reader scrolling up at the same time as something above shrinks holds nothing", async () => {
  const { user, presses, option, state } = await scrolledQuestion();
  // Above shrinks by 200 px (room 700 -> 500, clamp -200) and reader scrolls up 50 px (scrollTop -> 450, cardY 400 -> 450).
  state.scrollHeight = 1000;
  state.scrollTop = 450;
  state.cardY = 450;
  await user.click(option());
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});

test("Chat: something growing above that the chat follows in the same frame holds nothing, even if the guard's observer runs first", async () => {
  const observers: { cb: ResizeObserverCallback; targets: Set<Element> }[] = [];
  const Original = globalThis.ResizeObserver;
  vi.stubGlobal(
    "ResizeObserver",
    class {
      private entry: { cb: ResizeObserverCallback; targets: Set<Element> };
      constructor(cb: ResizeObserverCallback) {
        this.entry = { cb, targets: new Set() };
        observers.push(this.entry);
      }
      observe(target: Element) {
        this.entry.targets.add(target);
      }
      unobserve(target: Element) {
        this.entry.targets.delete(target);
      }
      disconnect() {
        this.entry.targets.clear();
      }
    },
  );
  try {
    const { user, presses, scroller, option, state } = await scrolledQuestion();
    // Moving scrollTop shifts the card's viewport position inversely, as a real scroller does.
    Object.defineProperty(scroller, "scrollTop", {
      configurable: true,
      get: () => state.scrollTop,
      set: (value: number) => {
        const next = Math.max(0, Math.min(value, Math.max(0, state.scrollHeight - state.clientHeight)));
        state.cardY -= next - state.scrollTop;
        state.scrollTop = next;
      },
    });
    const card = document.querySelector<HTMLElement>(".question")!;
    const column = document.querySelector<HTMLElement>(".chat__column")!;
    const guardObserver = observers.find((o) => o.targets.has(card));
    const chatObserver = observers.find((o) => o.targets.has(column) && !o.targets.has(card));
    expect(guardObserver).toBeDefined();
    expect(chatObserver).toBeDefined();

    // Page card above grows 64 -> 360 px (+296 px); guard's ResizeObserver fires before chat's follow().
    state.scrollHeight = 1496;
    state.cardY = 696;
    act(() => {
      guardObserver!.cb([], {} as ResizeObserver);
      chatObserver!.cb([], {} as ResizeObserver);
    });
    await act(() => new Promise((done) => requestAnimationFrame(done)));
    expect(state.scrollTop).toBe(996);
    expect(state.cardY).toBe(400);
    expect(option()).not.toHaveAttribute("aria-disabled");
    await user.click(option());
    await poll(() => presses.length, (n) => expect(n).toBe(1));
  } finally {
    vi.stubGlobal("ResizeObserver", Original);
  }
});

test("Chat: a scroll that cancels growth above so the card never moves on screen holds nothing", async () => {
  const { user, presses, scroller, option, state, nextFrame } = await scrolledQuestion();
  // Content above grows by 296 px and the scroller scrolls +296 px outside scrollOurselves
  // (e.g. browser scrollIntoView before ResizeObserver runs), leaving cardY at 400.
  state.scrollHeight = 1496;
  state.scrollTop = 996;
  fireEvent.scroll(scroller);
  await nextFrame();
  expect(option()).not.toHaveAttribute("aria-disabled");
  await user.click(option());
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});

test("Chat: fractional scrollTop above room at the end does not accumulate fake clamps when the reader scrolls", async () => {
  const { user, presses, scroller, option, state, nextFrame } = await scrolledQuestion();
  // On a Retina display or fractional zoom, scrollTop at the end can exceed integer (scrollHeight - clientHeight).
  state.scrollTop = 700.6;
  state.cardY = 399.4;
  fireEvent.scroll(scroller);
  await nextFrame();
  for (let i = 0; i < 3; i++) {
    state.scrollTop = 650.6;
    state.cardY = 449.4;
    fireEvent.scroll(scroller);
    await nextFrame();
    state.scrollTop = 700.6;
    state.cardY = 399.4;
    fireEvent.scroll(scroller);
    await nextFrame();
  }
  expect(option()).not.toHaveAttribute("aria-disabled");
  await user.click(option());
  await poll(() => presses.length, (n) => expect(n).toBe(1));
});
