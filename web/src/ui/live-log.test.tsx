// A live chat drawn from the message log (docs/app-protocol.md, "A live chat from the log"), against the mock's
// `/log/…`: its rows and what comes live as one chat, the list, reading and replying. What is drawn when is the kit's
// (crates/kit/src/live_log_tests.rs).
import { expect, onTestFinished, test, vi } from "vitest";
import { all, mock, openApp, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

const CHAT = "c-parity";
const live = (chat = CHAT) => mock(`/log/live?topic=t1&chat=${chat}`);
const row = (fields: object, chat = CHAT) => mock(`/log/row?chat=${chat}&row=${encodeURIComponent(JSON.stringify(fields))}`);
const say = (fields: object) => mock(`/log/message?message=${encodeURIComponent(JSON.stringify({ topic: "t1", log_chat: CHAT, ...fields }))}`);
const main = () => screen.getByRole("main", { name: "Web client parity" });
/** What the chat shows, in order: its messages and the quiet lines between them. */
const shown = () => all(".chat__scroll .chat__item").map((el) => (el.querySelector(".quiet-line") ?? el.querySelector(".bubble") ?? el).textContent?.trim());
const reads = () => sentFrames(["read"]);
const open = () => openApp("#/topic/t1", { before: () => live() });

test("draws its rows, and what came live until its row takes its place", async () => {
  await open();
  await waitFor(() => expect(shown()).toHaveLength(3));
  expect(shown()[0]).toBe("Bring the web client level");
  expect(shown()[1]).toMatch(/^Worked/);
  expect(shown()[2]).toBe("It is level now.");
  // None of what its messages held before: those have rows.
  const id = await say({ text: "One more thing.", sources: ["a/9"], said: [Date.now()] });
  await waitFor(() => expect(shown()).toHaveLength(4));
  const drawn = main().querySelector(`[data-message="${id}"]`);
  expect(drawn).toHaveTextContent("One more thing.");
  await row({ kind: "reply", text: "One more thing.", source: "a/9" });
  await row({ kind: "notice", name: "follow_up" });
  await waitFor(() => expect(shown().slice(3)).toEqual(["One more thing.", "Background work ended"]));
  // The same element: nothing moved.
  expect(main().querySelector(`[data-message="${id}"]`)).toBe(drawn);
  // Without `log`, from its messages.
  await mock("/log/live?topic=t1");
  await waitFor(() => expect(shown()).not.toContain("Background work ended"));
  expect(shown().length).toBeGreaterThan(0);
});

test("a chat that gets its log while it is open keeps its messages until its rows are read", async () => {
  await openApp("#/topic/t1");
  await waitFor(() => expect(shown().length).toBeGreaterThan(0));
  const before = shown();
  let fewest = before.length;
  const watch = new MutationObserver(() => void (fewest = Math.min(fewest, shown().length)));
  watch.observe(document, { subtree: true, childList: true });
  onTestFinished(() => mock("/delay?request=log.page&ms=0").then(() => {}));
  await mock("/delay?request=log.page&ms=300");
  await live();
  await waitFor(() => expect(sentFrames(["log"]).some((frame) => frame.action === "page")).toBe(true));
  expect(shown()).toEqual(before);
  await say({ text: "Said meanwhile.", sources: ["a/9"], said: [Date.now()] });
  await waitFor(() => expect(shown()).toContain("Said meanwhile."));
  await waitFor(() => expect(main().querySelector(`[data-message="${CHAT}.5"]`)).toBeInTheDocument());
  watch.disconnect();
  expect(fewest).toBeGreaterThan(0);
});

test("opens from this browser while the server is slow, and says what it waits for with nothing kept", async () => {
  const { store } = await openApp("#/topic/t1", { before: async () => { await live(); await mock("/delay?request=log.page&ms=600000"); } });
  await within(main()).findByText("Loading the chat");
  // Unread, and nothing of it seen: it stays unread, but for "Mark as read".
  await mock("/log/line?topic=t1&unread=2");
  await waitFor(() => expect(store.hasUnread({ chats: ["t1"] })).toBe(true));
  store.markRead("t1");
  expect(reads()).toEqual([]);
  expect(within(main()).queryByText("No messages yet")).toBeNull();
  await mock("/delay?request=log.page&ms=0");
  await mock("/fail?request=log.page&message=No");
  const { store: failed } = await reloadApp();
  await screen.findByText("This chat couldn't be read");
  expect(reads()).toEqual([]);
  expect(failed.hasUnread({ chats: ["t1"] })).toBe(true);
  await mock("/fail?request=log.page&clear");
  const { store: next } = await reloadApp();
  await waitFor(() => expect(shown()).toHaveLength(3));
  await waitFor(() => expect(reads().at(-1)).toMatchObject({ topic: "t1", n: 5, log_chat: CHAT }));
  expect(reads()).toHaveLength(1);
  expect(store).not.toBe(next);
  next.flush();
  await mock("/delay?request=log.page&ms=600000");
  await mock("/delay?request=log.changes&ms=600000");
  await reloadApp();
  await waitFor(() => expect(shown()).toHaveLength(3));
});

test("loads earlier rows as the reader is at the top, and says it above them when they can't be read", async () => {
  const { user } = await openApp("#/topic/t1", { before: async () => { await live("c-long"); await mock("/log/fail?worker=w-desk&older=1&on=1"); } });
  await waitFor(() => expect(shown()).toContain("Migration step 120"));
  // Asked by the chat, not the owner: no toast.
  const again = await within(main()).findByRole("button", { name: /Earlier messages couldn't be read/ });
  expect(all(".toast").map((el) => el.textContent)).toEqual([]);
  const asked = () => sentFrames(["log"]).filter((frame) => frame.action === "page").length;
  const before = asked();
  await new Promise((resolve) => setTimeout(resolve)); // sleep-ok: a turn of the event loop, for a loop that asks again
  expect(asked()).toBe(before);
  await mock("/log/fail?worker=w-desk&older=1&on=0");
  await user.click(again);
  await waitFor(() => expect(shown()).toContain("Migration step 1"));
});

test("marks what never got its row", async () => {
  await open();
  await waitFor(() => expect(shown()).toHaveLength(3));
  await say({ text: "A lost reply.", sources: ["a/1"], said: [Date.now()] });
  await waitFor(() => expect(shown()).toContain("A lost reply."));
  expect(within(main()).queryByText("Not in the message log")).toBeNull();
  await say({ text: "Next.", sources: ["a/2"], said: [Date.now()] });
  await row({ kind: "reply", text: "Next.", source: "a/2" });
  const mark = await within(main()).findByText("Not in the message log");
  expect(mark.closest(".chat__item")).toHaveTextContent("A lost reply.");
});

test("says of nothing that it has no row for the time offline, and has its minute anew once back", async () => {
  const { store } = await open();
  await waitFor(() => expect(shown()).toHaveLength(3));
  const mark = () => within(main()).queryByText("Not in the message log");
  vi.useFakeTimers({ shouldAdvanceTime: true, toFake: ["setTimeout", "clearTimeout", "Date"] });
  onTestFinished(async () => {
    vi.useRealTimers();
    await mock("/link?clear");
    await mock("/state?topic=t1&state=running");
  });
  // While it works, a row can still come.
  await mock("/state?topic=t1&state=idle");
  await waitFor(() => expect(store.state.topics.t1.state).toBe("idle"));
  // In steps, each with a turn of the event loop to draw in: more at once is a device that slept.
  const pass = async (seconds: number, until = () => false) => {
    for (let at = 0; at < seconds && !until(); at += 2) {
      await vi.advanceTimersByTimeAsync(2_000);
      await new Promise((resolve) => setImmediate(resolve));
    }
  };
  await say({ text: "On its way.", sources: ["a/1"], said: [Date.now()] });
  await waitFor(() => expect(shown()).toContain("On its way."));
  await mock("/link?refuse&drop");
  await waitFor(() => expect(store.isOnline).toBe(false));
  await pass(130);
  expect(shown()).toContain("On its way.");
  expect(mark()).toBeNull();
  await mock("/link?clear");
  // The wait for the next try passes as fast as the rest; the try itself takes the time it takes.
  while (!store.isOnline) {
    await pass(60, () => store.link.kind !== "waiting");
    await waitFor(() => expect(store.link.kind).not.toBe("connecting"));
  }
  expect(mark()).toBeNull();
  await pass(40);
  expect(mark()).toBeNull();
  await pass(40);
  await waitFor(() => expect(mark()).toBeInTheDocument());
});

test("reads up to the newest row, in the chat and from the list", async () => {
  const opened = await open();
  await waitFor(() => expect(shown()).toHaveLength(3));
  expect(reads().filter((frame) => frame.n)).toEqual([]);
  await row({ kind: "reply", text: "Unread.", source: "a/3" });
  await mock("/log/line?topic=t1&unread=1");
  await waitFor(() => expect(reads().at(-1)).toMatchObject({ topic: "t1", n: 6, log_chat: CHAT }));
  opened.store.show({ kind: "home" });
  await row({ kind: "reply", text: "While away.", source: "a/4" });
  await mock("/log/line?topic=t1&unread=2");
  const listed = all(".row").find((el) => el.textContent?.startsWith("Web client parity"))!;
  await waitFor(() => expect(within(listed).getByText("2")).toBeInTheDocument());
  const { store } = await reloadApp();
  store.markReadAll({ chats: ["t1"] });
  await waitFor(() => expect(reads().at(-1)).toMatchObject({ reads: [{ topic: "t1", n: 7, log_chat: CHAT }] }));
});

test("a row that comes later than its count is read too, once it is drawn", async () => {
  await open();
  await waitFor(() => expect(shown()).toHaveLength(3));
  onTestFinished(() => mock("/delay?request=log.changes&ms=0").then(() => {}));
  await mock("/delay?request=log.changes&ms=300");
  await row({ kind: "reply", text: "Unread.", source: "a/3" });
  await mock("/log/line?topic=t1&unread=1");
  await waitFor(() => expect(shown()).toContain("Unread."));
  await waitFor(() => expect(reads().at(-1)).toMatchObject({ topic: "t1", n: 6, log_chat: CHAT }));
});

test("a reply names the row it replies to", async () => {
  const { user } = await open();
  await waitFor(() => expect(shown()).toHaveLength(3));
  const message = main().querySelector<HTMLElement>(`[data-message="${CHAT}.5"]`)!;
  await user.click(within(message).getByRole("button", { name: "Reply" }));
  await user.type(within(main()).getByRole("textbox"), "Thanks{Enter}");
  await waitFor(() => expect(sentFrames(["send"]).at(-1)).toMatchObject({ topic: "t1", reply_to: `${CHAT}.5` }));
});

test("draws a chat someone shares from their log, and keeps nothing of it", async () => {
  const { store } = await openApp("#/topic/t1", { before: async () => { await mock("/log/share?on=1"); await live("c-ana"); } });
  const { BlobCache, keptLog } = await import("../model/storage");
  await waitFor(() => expect(shown()).toEqual(["This is the garden", "Plant the beans in May."]));
  const picture = () => main().querySelector(".tile img");
  await waitFor(() => expect(picture()).not.toBeNull());
  const files = sentFrames(["log"]).filter((frame) => frame.action === "file");
  expect(files[0].args).toMatchObject({ worker: "person:ana", chat: "c-ana" });
  // Beside it, an own chat's rows are kept.
  store.log.show("w-desk", CHAT);
  await waitFor(() => expect(store.log.draw("w-desk", CHAT, { showThinking: true, showToolCalls: true, mode: "normal" })?.shown.length).toBeGreaterThan(0));
  store.flush();
  await waitFor(async () => expect(await keptLog.load()).toContain("It is **level** now."));
  const kept = await keptLog.load();
  for (const its of ["person:ana", "Garden plan", "This is the garden", "Plant the beans"]) expect(kept).not.toContain(its);
  const id = store.log.draw("person:ana", "c-ana", { showThinking: true, showToolCalls: true, mode: "normal" })!.shown[0].blobs[0].id;
  // What this page has goes with it: the next one finds none in the browser.
  expect(await new BlobCache().blob(id)).toBeUndefined();

  // They share it no longer: its rows go from the screen.
  await mock("/log/share?on=0");
  await waitFor(() => expect(main()).toHaveTextContent("This chat is no longer shared with you"));
  expect(shown()).not.toContain("Plant the beans in May.");
  expect(picture()).toBeNull();
});
