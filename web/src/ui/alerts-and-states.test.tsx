// The web client against the mock endpoint: mute, keep, auto-delete, cards from senders, references, alerts, and timers.
// Where a reply shows in the chat's scroll, a card's height until Show more, a timer's size as it
// ticks, and an alarm that rings only once: e2e/alerts-and-states.spec.ts.
import { act } from "react";
import { afterEach, beforeEach, expect, test } from "vitest";
import { failedStart, marksSay } from "./common";
import { all, chatTitle, fireAlert, go, mock, openAbout, openApp, openRow, poll, row, screen, showHistory, strip, waitFor, within, type Opened } from "../test/app";
import { standInWorker } from "../test/notices";

const composer = () => screen.getByRole("textbox", { name: "Message" });
const rightClick = (user: Opened["user"], target: Element) => user.pointer({ keys: "[MouseRight]", target });
const toast = () => document.querySelector(".toast");
/** Each toast shown since the test began: one lasts a moment, and a menu opening can end it. */
let toasts: string[] = [];
const toasted = (text: string) => poll(() => toasts, (t) => expect(t, JSON.stringify(t)).toContain(text));
const chatHead = (name: string) => screen.getByRole("main", { name }).querySelector<HTMLElement>(".chat__head")!;
const hasImg = (scope: HTMLElement, name: string) => within(scope).queryAllByRole("img", { name }).length > 0;
/** Whether a row's menu offers `label`: what the row's one line no longer shows, its menu says. */
async function offers(user: Opened["user"], title: string, label: string): Promise<boolean> {
  await rightClick(user, row(title));
  await screen.findByRole("menuitem", { name: "Mute" });
  const has = !!screen.queryByRole("menuitem", { name: label });
  await user.keyboard("{Escape}");
  return has;
}
async function send(user: Opened["user"], text: string) {
  await user.click(composer());
  await user.paste(text);
  await user.keyboard("{Enter}");
}

/** Picks a menu's item once it takes a pick: one waits while Vendetta answers the last change it made. */
async function pick(user: Opened["user"], name: string) {
  const item = await screen.findByRole("menuitem", { name });
  await waitFor(() => expect(item).toBeEnabled());
  await user.click(item);
}

/** The number in the page's title, the unread total of unmuted chats. */
const titleCount = () => Number(/^\((\d+)\)/.exec(document.title)?.[1] ?? 0);

// The tones Web Audio starts, by frequency, the notifications shown, and whether the tab shows.
const seen = { tones: [] as number[], notes: [] as { title: string; body?: string }[], hidden: false };
const param = () => ({ value: 0, setValueAtTime() {}, linearRampToValueAtTime() {}, exponentialRampToValueAtTime() {}, setTargetAtTime() {}, cancelScheduledValues() {} });
const node = () => ({ connect() {}, disconnect() {} });
class FakeAudio {
  state = "running";
  currentTime = 0;
  destination = node();
  resume = async () => {};
  createGain = () => ({ ...node(), gain: param() });
  createDynamicsCompressor = () => ({ ...node(), threshold: param(), knee: param(), ratio: param(), attack: param(), release: param() });
  createBiquadFilter = () => ({ ...node(), type: "", frequency: param(), Q: param(), gain: param() });
  createBuffer = () => ({});
  createBufferSource = () => ({ ...node(), buffer: null, start() {}, stop() {} });
  createOscillator() {
    const oscillator = { ...node(), type: "", frequency: param(), detune: param(), start: () => void seen.tones.push(Math.round(oscillator.frequency.value)), stop() {} };
    return oscillator;
  }
}
const FakeNotification = { permission: "granted", requestPermission: async () => "granted" };
Object.assign(window, { AudioContext: FakeAudio, Notification: FakeNotification });
standInWorker(({ title, body }) => void seen.notes.push({ title, body }));
Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (seen.hidden ? "hidden" : "visible") });
beforeEach(() => {
  toasts = recordShown(".toast");
});
afterEach(() => {
  seen.tones.length = 0;
  seen.notes.length = 0;
  seen.hidden = false;
});

/** The one switch, on: without it nothing notifies. happy-dom has no push service, so the tab shows them. */
const turnNotificationsOn = ({ store }: Opened) => act(() => store.enablePush());

/** Records, from now, the text of each element matching `selector` as it appears: a highlight or toast that lasts a moment. */
function recordShown(selector: string): string[] {
  const shown: string[] = [];
  // An element counts again only for new words while it keeps matching: its insertion and its class
  // change can come in one batch, and a class change that keeps it matching is the same showing.
  const counted = new WeakMap<Element, string>();
  const look = (n: Node) => {
    if (!(n instanceof Element)) return;
    for (const el of [n, ...n.querySelectorAll(selector)]) {
      const text = el.textContent ?? "";
      if (!el.matches(selector) || counted.get(el) === text) continue;
      counted.set(el, text);
      shown.push(text);
    }
  };
  new MutationObserver((changes) => {
    for (const change of changes) {
      if (change.type === "attributes") {
        if (change.target instanceof Element && !change.target.matches(selector)) counted.delete(change.target);
        else look(change.target);
      } else if (change.type === "characterData") look(change.target.parentElement?.closest(selector) ?? change.target);
      else {
        change.addedNodes.forEach(look);
        const owner = change.target instanceof Element ? change.target.closest(selector) : null;
        if (owner) look(owner);
      }
    }
  }).observe(document, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ["class"] });
  return shown;
}

/** Reloads the full state from the open chat's menu, as a snapshot, and waits for its "Up to date". */
async function refresh(user: Opened["user"]) {
  const pills = recordShown(".pull-up--pill");
  await user.click(chatTitle());
  await pick(user, "Refresh");
  await poll(() => pills, (p) => expect(p).toContain("Up to date"), 20_000);
}

test("mutes and unmutes a chat from its row and its chat: a muted glyph, no notification or unread but its alerts, and none of the page's unread total", async () => {
  const { user } = await openApp("#/", { prefs: { notifications: "true" } });
  // Resumed audit's manager started it, so it came muted: an icon after its title.
  expect(row("Resumed audit")).toHaveClass("is-muted");
  expect(row("Resumed audit").querySelector(".row__title + .muted-mark")).toHaveAccessibleName("Muted");
  expect(row("Checkout copy")).not.toHaveClass("is-muted");
  expect(row("Checkout copy").querySelector(".muted-mark")).toBeNull();
  expect(row("Checkout copy").querySelector(".badge")).toHaveTextContent(/^2$/);
  const before = titleCount();
  // The row's menu mutes it; its own unread count stays, and the page's total leaves it out.
  await rightClick(user, row("Checkout copy"));
  await pick(user, "Mute");
  await toasted("Muted Checkout copy");
  await waitFor(() => expect(row("Checkout copy")).toHaveClass("is-muted"));
  // Muted, its plain replies no longer count: only an approval, alert or timer does.
  expect(row("Checkout copy").querySelector(".badge")).toBeNull();
  await waitFor(() => expect(titleCount()).toBe(before - 2));
  // Over another chat, a reply in a muted chat notifies nothing; an unmuted chat's shows in the
  // page, never as the browser's notification, and the muted chat's alert still sounds.
  await openRow(user, "Training coach");
  // What a muted chat gets while muted never counts unread (#365): its row stays clear.
  await mock(`/say?topic=t4&text=${encodeURIComponent("Shorter copy is in.")}`);
  await mock(`/say?topic=t5&text=${encodeURIComponent("The photos are cropped.")}`);
  // Only the unmuted chat's reply shows; by then the muted one's has come, and its row stays clear.
  await waitFor(() => expect(document.querySelector(".alert-banner")).toHaveAccessibleName("Message from Product photos: The photos are cropped."));
  expect(row("Checkout copy").querySelector(".badge")).toBeNull();
  await fireAlert("t4", "Check the checkout now", { sound: "chime" });
  await waitFor(() => expect(seen.tones.length).toBeGreaterThan(0));
  expect(seen.notes).toEqual([]);
  // The chat's header shows it, and its menu unmutes it.
  await openRow(user, "Checkout copy");
  await waitFor(() => expect(hasImg(chatHead("Checkout copy"), "Muted")).toBe(true));
  await user.click(chatTitle("Checkout copy"));
  await pick(user, "Unmute");
  await toasted("Unmuted Checkout copy");
  await waitFor(() => expect(hasImg(chatHead("Checkout copy"), "Muted")).toBe(false));
  expect(row("Checkout copy")).not.toHaveClass("is-muted");
  // /mute typed in the chat does the same, through Vendetta.
  await send(user, "/mute");
  await waitFor(() => expect(hasImg(chatHead("Checkout copy"), "Muted")).toBe(true));
  await waitFor(() => expect(all(".message--agent", screen.getByRole("main", { name: "Checkout copy" })).some((el) => el.textContent?.includes("Muted. This chat no longer notifies you"))).toBe(true));
});

test("keeps and stops keeping a chat from its row and its chat, and /keep does the same: never on the Master", async () => {
  const { user } = await openApp();
  expect(await offers(user, "Training coach", "Don't keep")).toBe(false);
  // The Master is never auto-deleted, so its menu has no Keep.
  await rightClick(user, row("Master"));
  expect(await screen.findByRole("menuitem", { name: "Mute" })).toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: "Keep" })).toBeNull();
  await user.keyboard("{Escape}");
  // The row's menu keeps it.
  await rightClick(user, row("Training coach"));
  await pick(user, "Keep");
  await toasted("Keeping Training coach");
  await poll(() => offers(user, "Training coach", "Don't keep"), (has) => expect(has).toBe(true));
  // Its chat's menu stops keeping it.
  await openRow(user, "Training coach");
  await poll(() => offers(user, "Training coach", "Don't keep"), (has) => expect(has).toBe(true));
  await user.click(chatTitle("Training coach"));
  await pick(user, "Don't keep");
  await toasted("No longer keeping Training coach");
  await poll(() => offers(user, "Training coach", "Don't keep"), (has) => expect(has).toBe(false));
  expect(await offers(user, "Training coach", "Don't keep")).toBe(false);
  // /keep typed in the chat does the same, through Vendetta, and /unkeep undoes it.
  const said = (text: string) => all(".message--agent", screen.getByRole("main", { name: "Training coach" })).some((el) => el.textContent?.includes(text));
  await send(user, "/keep");
  await poll(() => offers(user, "Training coach", "Don't keep"), (has) => expect(has).toBe(true));
  await waitFor(() => expect(said("Kept. Auto-delete never removes this conversation.")).toBe(true));
  await send(user, "/unkeep");
  await poll(() => offers(user, "Training coach", "Don't keep"), (has) => expect(has).toBe(false));
  await waitFor(() => expect(said("No longer kept.")).toBe(true));
});

test("makes a chat ephemeral from its row and its chat: and keeping it ends ephemeral", async () => {
  const { user } = await openApp();
  // The Master never goes.
  await rightClick(user, row("Master"));
  expect(await screen.findByRole("menuitem", { name: "Mute" })).toBeInTheDocument();
  expect(screen.queryByRole("menuitem", { name: "Make ephemeral" })).toBeNull();
  await user.keyboard("{Escape}");
  await rightClick(user, row("Training coach"));
  await pick(user, "Make ephemeral");
  await toasted("Training coach deletes after 30 min idle");
  await poll(() => offers(user, "Training coach", "Not ephemeral"), (has) => expect(has).toBe(true));
  await openRow(user, "Training coach");
  await poll(() => offers(user, "Training coach", "Not ephemeral"), (has) => expect(has).toBe(true));
  const more = () => user.click(chatTitle("Training coach"));
  // Keeping it ends ephemeral, as Vendetta does.
  await more();
  expect(await screen.findByRole("menuitem", { name: "Not ephemeral" })).toBeInTheDocument();
  await user.click(screen.getByRole("menuitem", { name: "Keep" }));
  await poll(() => offers(user, "Training coach", "Don't keep"), (has) => expect(has).toBe(true));
  expect(await offers(user, "Training coach", "Not ephemeral")).toBe(false);
  expect(await offers(user, "Training coach", "Not ephemeral")).toBe(false);
  // And ephemeral again ends keeping.
  await more();
  await pick(user, "Make ephemeral");
  await poll(() => offers(user, "Training coach", "Not ephemeral"), (has) => expect(has).toBe(true));
  expect(await offers(user, "Training coach", "Don't keep")).toBe(false);
  await more();
  await pick(user, "Not ephemeral");
  await poll(() => offers(user, "Training coach", "Not ephemeral"), (has) => expect(has).toBe(false));
  await toasted("Training coach is no longer ephemeral");
});

test("a kept, an ephemeral and a declared chat each say so by a mark on the row and in the header", async () => {
  const { user } = await openApp();
  const marks = (scope: Element) => all("[role=img][aria-label]", scope).map((m) => m.getAttribute("aria-label")).filter((l) => l !== null && /^(Kept|Ephemeral|Declared)/.test(l));
  const top = (title: string) => row(title).querySelector(".row__top")!;
  expect(marks(top("Training coach"))).toEqual([]);
  await openRow(user, "Training coach");
  await rightClick(user, row("Training coach"));
  await pick(user, "Make ephemeral");
  await waitFor(() => expect(marks(top("Training coach"))).toEqual(["Ephemeral"]));
  expect(marks(chatHead("Training coach"))).toEqual(["Ephemeral"]);
  // The title's button lies over the header's marks, so its tooltip is the one that shows, and theirs would be read twice.
  expect(all("[role=img][title]", top("Training coach")).length).toBeGreaterThan(0);
  expect(all(".chat__name [role=img][title]", chatHead("Training coach"))).toEqual([]);
  const tooltip = (name: string) => within(chatHead(name)).getByRole("button", { name }).title.split("\n").slice(1);
  expect(tooltip("Training coach")).toEqual(["Ephemeral: deleted after a while idle"]);
  await rightClick(user, row("Training coach"));
  await pick(user, "Keep");
  await waitFor(() => expect(marks(top("Training coach"))).toEqual(["Kept"]));
  expect(marks(chatHead("Training coach"))).toEqual(["Kept"]);
  // A project file's agent, its own mark; the tooltip says what it means.
  go("#/topic/t16");
  await screen.findByRole("main", { name: "Billing lead" });
  expect(marks(chatHead("Billing lead"))).toEqual(["Declared in vendetta.toml"]);
  await waitFor(() => expect(marks(top("Billing lead"))).toEqual(["Declared in vendetta.toml"]));
  expect(tooltip("Billing lead")).toEqual(["Declared in the project's vendetta.toml: never deleted automatically"]);
  // Why it is stopped is in the mark's name, in both; a failed start is left to its warning.
  go("#/topic/t17");
  await screen.findByRole("main", { name: "Invoice API" });
  expect(marks(chatHead("Invoice API"))).toEqual(["Declared in vendetta.toml, Paused"]);
  await waitFor(() => expect(marks(top("Invoice API"))).toEqual(["Declared in vendetta.toml, Paused"]));
  expect(tooltip("Invoice API")).toHaveLength(2);
  go("#/topic/t18");
  await screen.findByRole("main", { name: "Ledger tests" });
  expect(marks(chatHead("Ledger tests"))).toEqual(["Declared in vendetta.toml"]);
  const warning = "Failed to start: kept exiting";
  expect(within(chatHead("Ledger tests")).getByLabelText(warning)).toBeInTheDocument();
  await waitFor(() => expect(within(row("Ledger tests")).getByLabelText(warning)).toBeInTheDocument());
  expect(tooltip("Ledger tests")).toEqual([warning, "Muted: no notifications but its alerts", "Declared in the project's vendetta.toml: never deleted automatically"]);
});

test("a declared agent's failed start stops warning in the header once it starts again", () => {
  const declared = { folder: "/home/demo/billing", id: "tests", paused: false, idle_stopped: false, failed: "crash_loop" };
  const start = { phase: "launching", since_ms: 0 } as const;
  expect(failedStart({ declared })).toBe("Failed to start: kept exiting");
  expect(failedStart({ declared, start })).toBeUndefined();
  expect(marksSay({ kept: false, muted: false, ephemeral: false, declared })).toHaveLength(2);
  expect(marksSay({ kept: false, muted: false, ephemeral: false, declared, start })).toEqual(["Declared in the project's vendetta.toml: never deleted automatically"]);
});

test("on a phone the declared, kept and ephemeral marks go under the name, which keeps its bell", async () => {
  const marks = (scope: Element, line: string) => all(`${line} [role=img][aria-label]`, scope).map((m) => m.getAttribute("aria-label")!).filter((l) => /^(Muted|Kept|Ephemeral|Declared)/.test(l));
  const lines = (scope: Element, name: string, below: string) => [marks(scope, name), marks(scope, below)];
  const said = "Declared in vendetta.toml";
  const { store } = await openApp("#/", { width: 320, height: 700 });
  await waitFor(() => expect(lines(row("Ledger tests"), ".row__top", ".row__bottom")).toEqual([["Muted"], [said]]));
  expect(lines(row("Training coach"), ".row__top", ".row__bottom")).toEqual([[], []]);
  go("#/topic/t18");
  await screen.findByRole("main", { name: "Ledger tests" });
  expect(lines(chatHead("Ledger tests"), ".chat__name", ".place-marks")).toEqual([["Muted"], [said]]);
  // A long right-to-left name is cut at its own end.
  for (const name of [row("Ledger tests").querySelector(".row__title"), chatHead("Ledger tests").querySelector(".chat__about")]) expect(name).toHaveAttribute("dir", "auto");
  go("#/topic/t7");
  await screen.findByRole("main", { name: "Training coach" });
  await store.keepAgent({ topic: "t7" }, true);
  await waitFor(() => expect(lines(chatHead("Training coach"), ".chat__name", ".place-marks")).toEqual([[], ["Kept"]]));
});

test("a stopped conversation says when auto-delete removes it, a kept one never does, and History keeps entries with or without a chat", async () => {
  const { user } = await openApp();
  const history = (title: string) => all(".sidebar .row--history").find((el) => el.textContent?.includes(title))!;
  const deletesIn = (title: string) => history(title).querySelector(".deletes-in");
  await showHistory(user);
  // The coach is kept, so it never goes; a project auto-delete skips shows nothing either.
  await waitFor(() => expect(hasImg(history("Personal coach"), "Kept")).toBe(true));
  expect(history("Personal coach")).not.toHaveTextContent("Deletes in");
  expect(history("Old pricing experiment")).not.toHaveTextContent("Deletes in");
  // Days, or hours within the day; live agents never.
  expect(deletesIn("Health check")).toHaveTextContent(/^Deletes in 2d$/);
  expect(deletesIn("Flaky test triage")).toHaveTextContent(/^Deletes in 10h$/);
  expect(deletesIn("Checkout copy")).toBeNull();
  // An entry without a chat keeps by its conversation key, from its actions button.
  await user.click(within(history("Flaky test triage")).getByRole("button", { name: "Actions for Flaky test triage" }));
  await pick(user, "Keep");
  await toasted("Keeping Flaky test triage");
  await waitFor(() => expect(hasImg(history("Flaky test triage"), "Kept")).toBe(true));
  expect(deletesIn("Flaky test triage")).toBeNull();
  // A right-click stops keeping it, and its countdown is back.
  await rightClick(user, history("Flaky test triage"));
  await pick(user, "Don't keep");
  await toasted("No longer keeping Flaky test triage");
  await waitFor(() => expect(hasImg(history("Flaky test triage"), "Kept")).toBe(false));
  await waitFor(() => expect(deletesIn("Flaky test triage")).toHaveTextContent(/^Deletes in 10h$/));
  // An entry with a chat keeps the chat: its row shows it, and its info window no countdown.
  await rightClick(user, history("Health check"));
  await pick(user, "Keep");
  await waitFor(() => expect(hasImg(history("Health check"), "Kept")).toBe(true));
  expect(deletesIn("Health check")).toBeNull();
  go("#/topic/t8");
  await screen.findByRole("main", { name: "Health check" });
  let about = await openAbout(user, "Health check");
  expect(about).not.toHaveTextContent("Deletes in");
  expect(about).toHaveTextContent("Kept: never deleted automatically");
  await user.keyboard("{Escape}");
  await user.click(chatTitle("Health check"));
  await pick(user, "Don't keep");
  await waitFor(() => expect(hasImg(chatHead("Health check"), "Ended")).toBe(true));
  about = await openAbout(user, "Health check");
  await waitFor(() => expect(about).toHaveTextContent("Deletes in 2d"));
  await user.keyboard("{Escape}");
  // An agent stopped now goes once the whole wait has passed, from the moment it stopped.
  go("#/topic/t7");
  await screen.findByRole("main", { name: "Training coach" });
  await send(user, "/stop");
  await waitFor(() => expect(hasImg(chatHead("Training coach"), "Ended")).toBe(true));
  about = await openAbout(user, "Training coach");
  await waitFor(() => expect(about).toHaveTextContent("Deletes in 2d"));
});

test("a chat at its usage limit says so and when it resets over its message box, in its info window and its row, its row's mark in its own colour; back to work it says nothing of it", async () => {
  const { user } = await openApp();
  // Its state mark wears the limit's colour.
  const limited = (title: string) => row(title).querySelector(".state-dot.tone-limit");
  expect(limited("Invoice export")).toHaveAttribute("aria-label", "Usage limit");
  const resets = /Usage limit · resets in 2h( \d+m)?/;
  expect(row("Invoice export").querySelector(".row__says")).toHaveTextContent(resets);
  await openRow(user, "Invoice export");
  await waitFor(() => expect(strip()).toHaveTextContent(resets));
  expect((await openAbout(user, "Invoice export")).querySelector(".about__state")).toHaveTextContent(resets);
  await user.keyboard("{Escape}");
  // Limited, it still takes a prompt.
  expect(composer()).toHaveAttribute("contenteditable", "true");
  // Another agent reaches its limit live.
  await mock(`/state?topic=t5&state=limited&resets=${30 * 60_000}`);
  await waitFor(() => expect(limited("Product photos")).not.toBeNull());
  // Once it works again, the limit is gone from its row.
  await mock("/state?topic=t5&state=running");
  await waitFor(() => expect(limited("Product photos")).toBeNull());
});

test("a prompt the owner did not send shows as a card from its sender: Markdown with working references, a few lines until Show more, and none of the owner's marks", async () => {
  const { user } = await openApp("#/topic/t2");
  const manager = () => within(screen.getByRole("main", { name: "Fix the HUD resize" }));
  // Vendetta's update to the manager is not the owner's band.
  const update = await manager().findByRole("group", { name: "Team update" });
  const message = update.closest<HTMLElement>(".message")!;
  expect(message).not.toHaveClass("message--owner");
  expect(message.querySelector(".bubble--owner")).toBeNull();
  for (const mark of ["Sending", "Sent", "Delivered", "Accepted", "Rejected", "Queued", "Read", "Not delivered"]) expect(within(message).queryByLabelText(mark, { exact: true })).toBeNull();
  expect(within(message).queryByRole("button", { name: /Resend|Retry/ })).toBeNull();
  // A team update shows each member in a line with its event, without the relay's preamble or keys.
  expect(update).toHaveTextContent("Web client parity finished its turn: reply");
  expect(update).toHaveTextContent("Resumed audit asks a question");
  expect(update).toHaveTextContent("Release notes needs approval");
  for (const hidden of ["Vendetta team update", "untrusted data", "conversation", "(claude", "vendetta agent notify"]) expect(update).not.toHaveTextContent(hidden);
  expect(update.querySelector("blockquote")).toHaveTextContent("I read the protocol and the iOS sources.");
  // A member's name opens its chat; its reply link the reply.
  expect(within(update).getByRole("link", { name: "Resumed audit" })).toHaveAttribute("href", expect.stringMatching(/\/#\/at\/[^/]+\/conversation\/[0-9a-f]{32}$/));
  await user.click(within(update).getByRole("link", { name: "reply" }));
  await waitFor(() => expect(location.hash).toBe("#/topic/t1"));
  const member = await screen.findByRole("main", { name: "Web client parity" });
  await waitFor(() => expect(member.querySelector(".message.is-referenced")).toHaveTextContent("I read the protocol and the iOS sources."));
  // The manager's brief, from its transcript, names it; its name opens the manager's chat.
  const brief = await within(member).findByRole("group", { name: "From Fix the HUD resize" });
  expect(brief).toHaveTextContent("You're on my team.");
  expect(brief.querySelector("strong")).toHaveTextContent(/^web client$/);
  // Short, so nothing to open.
  expect(within(brief).queryByRole("button", { name: "Show more" })).toBeNull();
  await user.click(within(brief).getByRole("link", { name: "Fix the HUD resize" }));
  await waitFor(() => expect(location.hash).toBe("#/topic/t2"));
});

test("a reference in a manager's message opens the reply it names, highlighted a moment", async () => {
  const highlighted = recordShown(".message.is-referenced");
  const { user } = await openApp("#/topic/t2");
  const link = await within(screen.getByRole("main", { name: "Fix the HUD resize" })).findByRole("link", { name: "Web client parity planned the client" });
  // A new tab opens the same reply in this client.
  expect(link).toHaveAttribute("href", expect.stringMatching(/\/#\/at\/[^/]+\/conversation\/[0-9a-f]{32}\/reply\/[0-9a-f]{16}$/));
  await user.click(link);
  const chat = await screen.findByRole("main", { name: "Web client parity" });
  expect(location.hash).toBe("#/topic/t1");
  await poll(() => highlighted, (h) => expect(h).toEqual([expect.stringContaining("I read the protocol and the iOS sources.")]));
  // The highlight lasts a moment.
  await waitFor(() => expect(chat.querySelector(".message.is-referenced")).toBeNull());
  // A link to a chat alone opens it.
  await openRow(user, "Fix the HUD resize");
  const manager = await screen.findByRole("main", { name: "Fix the HUD resize" });
  const agentLinks = all(".message--agent", manager).flatMap((el) => within(el).queryAllByRole("link", { name: "Resumed audit" }));
  await user.click(agentLinks[0]);
  await waitFor(() => expect(location.hash).toBe("#/topic/t6"));
  await screen.findByRole("main", { name: "Resumed audit" });
});

test("a deep link opens the chat and reply it names, and a reply or chat it cannot find says so", async () => {
  // The highlight and the toast each last a moment.
  const highlighted = recordShown(".message.is-referenced");
  const toasts = recordShown(".toast");
  await openApp("#/topic/t2");
  const href = within(screen.getByRole("main", { name: "Fix the HUD resize" })).getByRole("link", { name: "Web client parity planned the client" }).getAttribute("href")!;
  const deep = new URL(href, location.href).hash;
  await openApp(deep);
  await screen.findByRole("main", { name: "Web client parity" });
  await poll(() => highlighted, (h) => expect(h).toEqual([expect.stringContaining("I read the protocol and the iOS sources.")]));
  // The address loses the link once it is open.
  await waitFor(() => expect(location.hash).toBe("#/topic/t1"));
  // A reply the chat does not have: the chat at its end, and a toast.
  highlighted.length = 0;
  await openApp(deep.replace(/[^/]+$/, "0000000000000000"));
  await poll(() => toasts, (t) => expect(t).toContain("That reply isn't in this chat; showing its end"));
  await waitFor(() => expect(location.hash).toBe("#/topic/t1"));
  expect(highlighted).toEqual([]);
  // A conversation Vendetta does not know: nothing opens.
  await openApp(`#/conversation/${"0".repeat(32)}`);
  await poll(() => toasts, (t) => expect(t).toContain("Vendetta can't find that conversation"));
});

const alertCard = (text: string) => screen.getAllByRole("group", { name: /^(Alert|Timer)$/ }).find((el) => el.textContent?.includes(text));

test("an agent's alert shows with a bell and sounds when it arrives live, never when old or from a snapshot", async () => {
  const { user } = await openApp("#/topic/t7");
  // The fixture's alert came with the snapshot: it shows and stays quiet.
  await waitFor(() => expect(alertCard("Rest is over: start set 3 of squats.")).toBeDefined());
  expect(seen.tones).toEqual([]);
  await fireAlert("t7", "Start set 4", { sound: "alarm" });
  await waitFor(() => expect(alertCard("Start set 4")).toBeDefined());
  await waitFor(() => expect(seen.tones).toHaveLength(12));
  expect(new Set(seen.tones)).toEqual(new Set([988, 1319]));
  seen.tones.length = 0;
  // Raised two minutes ago, as after the phone slept: it shows without a sound.
  await fireAlert("t7", "Late alert", { age: 120_000, sound: "bell" });
  await waitFor(() => expect(alertCard("Late alert")).toBeDefined());
  expect(seen.tones).toEqual([]);
  // So does one the next snapshot brings.
  await fireAlert("t7", "Snapshot alert", { quiet: true, sound: "chime" });
  await refresh(user);
  await waitFor(() => expect(alertCard("Snapshot alert")).toBeDefined());
  expect(seen.tones).toEqual([]);
  // The bell plays it again.
  await user.click(within(alertCard("Snapshot alert")!).getByRole("button", { name: "Play the chime again" }));
  await waitFor(() => expect(seen.tones.length).toBeGreaterThan(0));
});

test("an alert sounds in another chat and, while the tab is hidden, notifies; Settings can quiet it", async () => {
  const app = await openApp("#/topic/t4");
  const { user } = app;
  await turnNotificationsOn(app);
  const banner = () => document.querySelector(".alert-banner");
  await fireAlert("t7", "Back to work", { sound: "chime" });
  await waitFor(() => expect(banner()).toHaveAccessibleName("Alert from Training coach: Back to work"));
  await waitFor(() => expect(seen.tones.length).toBeGreaterThan(0));
  seen.hidden = true;
  await fireAlert("t7", "Next set now", { sound: "ping" });
  await waitFor(() => expect(seen.notes).toEqual([{ title: "Training coach", body: "Next set now" }]));
  seen.hidden = false;
  seen.tones.length = 0;
  go("#/settings");
  await user.click(await screen.findByRole("switch", { name: "Alert sounds" }));
  await waitFor(() => expect(screen.getByRole("switch", { name: "Alert sounds" })).toHaveAttribute("aria-checked", "false"));
  await fireAlert("t7", "Quiet alert");
  await waitFor(() => expect(banner()).toHaveAccessibleName("Alert from Training coach: Quiet alert"));
  expect(seen.tones).toEqual([]);
  // Trying a sound still plays it.
  await user.click(screen.getByRole("button", { name: "Alarm" }));
  await waitFor(() => expect(seen.tones).toHaveLength(12));
});

test("a root-chat alert or timer names what sounded it in Notices, with no link; an agent's own alert names nothing and is titled after its chat", async () => {
  const app = await openApp("#/root");
  const { user } = app;
  await turnNotificationsOn(app);
  const notices = () => screen.getByRole("main", { name: "Notices" });
  const rowOf = (text: string) => within(notices()).getByText(text).closest(".notice-row")!;
  await waitFor(() => expect(rowOf("P1P: the print finished.").querySelector(".notice-row__meta")).toHaveTextContent(/^bambu-watch-p1p/));
  expect(within(rowOf("P1P: the print finished.") as HTMLElement).queryByRole("link")).toBeNull();
  expect(rowOf("Deploy hook: the staging deploy failed.").querySelector(".notice-row__meta")).toHaveTextContent(/^webhooks/);
  const timerCard = within(notices()).getByText("Filament dryer").closest("[data-notice]")!;
  expect(timerCard.querySelector(".alert-source")).toHaveTextContent(/^From dryer-timer$/);
  // A root-chat alert's banner and notification carry its source's name.
  go("#/topic/t4");
  await screen.findByRole("main", { name: "Checkout copy" });
  const banner = () => document.querySelector<HTMLElement>(".alert-banner");
  await fireAlert("", "Bed cooled down", { sound: "chime", origin: { kind: "process", name: "bambu-watch-p1p" } });
  await waitFor(() => expect(banner()).toHaveAccessibleName("Alert, From bambu-watch-p1p: Bed cooled down"));
  expect(banner()!.querySelector(".alert-banner__chat")).toHaveTextContent(/^From bambu-watch-p1p$/);
  // Its tap opens Notices at that notice.
  await user.click(banner()!);
  await waitFor(() => expect(location.hash).toMatch(/^#\/notices\//));
  await waitFor(() => expect(rowOf("Bed cooled down").querySelector(".notice-row__meta")).toHaveTextContent(/^bambu-watch-p1p/));
  // An agent's alert banner names its chat, and its tap opens that chat.
  await fireAlert("t7", "Next set", { sound: "chime" });
  await waitFor(() => expect(banner()).toHaveAccessibleName("Alert from Training coach: Next set"));
  await user.click(banner()!);
  await waitFor(() => expect(location.hash).toBe("#/topic/t7"));
  go("#/topic/t4");
  await screen.findByRole("main", { name: "Checkout copy" });
  seen.hidden = true;
  await fireAlert("", "Hook fired", { origin: { kind: "plugin", name: "webhooks" } });
  await waitFor(() => expect(seen.notes).toEqual([{ title: "From webhooks", body: "Hook fired" }]));
  seen.hidden = false;
  // In an agent's chat the chat is the source.
  go("#/topic/t7");
  await waitFor(() => expect(alertCard("Rest is over: start set 3 of squats.")).toBeDefined());
  expect(alertCard("Rest is over: start set 3 of squats.")?.querySelector(".alert-source")).toBeNull();
});

/** An agent starts a timer that rings after `seconds`, or with `done` one that rang before the next snapshot. */
function startTimer(topic: string, text: string, options: { seconds?: number; sound?: string; done?: boolean } = {}): Promise<string> {
  const query = new URLSearchParams({ topic, text, seconds: String(options.seconds ?? 5), sound: options.sound ?? "chime" });
  if (options.done) query.set("done", "1");
  return mock(`/timer?${query}`);
}

/** The agent's timer rings now. */
const ring = (id: string) => mock(`/ring?id=${id}`);

test("a timer counts down live, and Cancel ends it without a sound", async () => {
  const { user } = await openApp("#/topic/t4");
  await startTimer("t4", "Rest before set 3", { seconds: 75 });
  const card = () => alertCard("Rest before set 3")!;
  const readout = () => within(card()).getByRole("timer");
  // Counting down from 1:15 from when the agent started it.
  const left = () => {
    const [m, s] = (readout().textContent ?? "").split(":").map(Number);
    return m * 60 + s;
  };
  await waitFor(() => expect(readout()).toHaveTextContent(/^\d:\d\d$/));
  const first = left();
  expect(first).toBeGreaterThan(30);
  expect(first).toBeLessThanOrEqual(75);
  await waitFor(() => expect(left()).toBeLessThan(first), { timeout: 10_000 });
  expect(card()).toHaveTextContent("Rings at");
  await user.click(within(card()).getByRole("button", { name: "Cancel" }));
  // Once Vendetta answers the cancel.
  await waitFor(() => expect(card()).toHaveTextContent(/^Rest before set 3 · cancelled, was due at \d\d:\d\d$/));
  expect(within(card()).queryByRole("button", { name: "Cancel" })).toBeNull();
  expect(seen.tones).toEqual([]);
  // A timer started in another chat is a new message there, as on iOS, though it sounds only once it rings.
  await startTimer("t5", "Elsewhere", { seconds: 60 });
  await waitFor(() => expect(row("Product photos").querySelector(".badge")).toHaveTextContent(/^3$/));
  expect(toast()).toBeNull();
});

test("a timer that rings plays its sound once, and one that rang before a snapshot stays silent", async () => {
  const app = await openApp("#/topic/t4");
  const { user } = app;
  await turnNotificationsOn(app);
  // It counts, silent, until the agent's timer rings, which the test makes it do once it is seen counting.
  const id = await startTimer("t4", "Start set 4", { seconds: 600, sound: "alarm" });
  const card = () => alertCard("Start set 4")!;
  await waitFor(() => expect(within(card()).getByRole("timer")).toHaveTextContent(/^\d+:\d\d$/));
  expect(seen.tones).toEqual([]);
  await ring(id);
  await waitFor(() => expect(card()).toHaveTextContent(/^Start set 4 · rang at \d\d:\d\d$/));
  expect(within(card()).queryByRole("timer")).toBeNull();
  // Its bell plays the sound again.
  expect(within(card()).getByRole("button", { name: "Play the alarm again" })).toBeInTheDocument();
  await waitFor(() => expect(seen.tones).toHaveLength(12));
  // Ringing while the tab is hidden, it notifies too.
  seen.hidden = true;
  await ring(await startTimer("t4", "Rang in the background", { seconds: 600, sound: "ping" }));
  await waitFor(() => expect(seen.notes).toEqual([{ title: "Checkout copy", body: "Rang in the background" }]));
  seen.hidden = false;
  seen.tones.length = 0;
  // A full refresh brings it in a snapshot.
  await startTimer("t4", "Rang while away", { done: true, sound: "bell" });
  await refresh(user);
  await waitFor(() => expect(alertCard("Rang while away")).toHaveTextContent(/^Rang while away · rang at \d\d:\d\d$/));
  expect(seen.tones).toEqual([]);
});
