// The chats read from the message log, against the mock's two computers (mock/log.ts): the list, reading one,
// a computer that can't be reached, catching up, and what this device keeps.
import { fireEvent } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { all, mock, openApp, reloadApp, screen, sentFrames, showHistory, waitFor, within } from "../test/app";

const rows = () => all(".row--log");
const logged = (text: string) => {
  const found = rows().find((el) => el.textContent?.includes(text));
  if (!found) throw new Error(`no chat ${text}`);
  return found;
};
type User = Awaited<ReturnType<typeof openApp>>["user"];
async function openList(user: User) {
  await showHistory(user);
  await user.click(await screen.findByRole("radio", { name: "All chats" }));
}
const asks = (action: string) => sentFrames(["log"]).filter((frame) => frame.action === action);
const chat = (name: string) => screen.findByRole("main", { name });
/** What the open chat shows, in order: its messages and the quiet lines between them. */
const shown = () => all(".log-chat .chat__item").map((el) => (el.querySelector(".quiet-line") ?? el.querySelector(".bubble"))?.textContent);

test("lists every computer's chats, the last active first, and finds one", async () => {
  const { user } = await openApp();
  // Nothing is asked before the list is looked at.
  expect(asks("computers")).toHaveLength(0);
  await openList(user);
  await waitFor(() => expect(rows()).toHaveLength(3));
  expect(rows().map((el) => el.querySelector(".row__title")?.textContent)).toEqual(["Web client parity", "Boiler schedule", "Spring migration"]);
  expect(logged("Spring migration")).toHaveTextContent(/desk · billing/);
  expect(logged("Spring migration")).not.toHaveTextContent("as of");
  expect(logged("Boiler schedule")).toHaveTextContent(/attic.*as of/);
  await user.type(screen.getByRole("searchbox", { name: "Search history" }), "attic");
  await waitFor(() => expect(rows()).toHaveLength(1));
  await user.click(screen.getByRole("radio", { name: "Agents" }));
  expect(rows()).toHaveLength(0);
});

test("reads a chat in the log's order, with what the agent did between, and offers nothing to send", async () => {
  const { user } = await openApp();
  await openList(user);
  await user.click(await waitFor(() => within(logged("Web client parity")).getByRole("link")));
  const main = await chat("Web client parity");
  await waitFor(() => expect(shown()).toEqual(["Bring the web client level", "3 tool callsBash ×2, Read · 1 failed", "It is level now."]));
  expect(within(main).queryByRole("textbox")).toBeNull();
  expect(within(main).queryByRole("button", { name: "Reply" })).toBeNull();
  expect(within(main).queryByRole("button", { name: "Listen" })).toBeNull();
  // A reply written meanwhile comes by itself.
  await mock("/log/say?chat=c-parity&text=And%20the%20tests%20pass.");
  await waitFor(() => expect(shown().at(-1)).toBe("And the tests pass."));
  await user.click(within(main).getByRole("button", { name: "Open chat" }));
  await waitFor(() => expect(location.hash).toBe("#/topic/t1"));
  // Closed, it is asked about no more.
  await user.click(await screen.findByRole("button", { name: "Back to chats" }));
  const before = sentFrames(["log"]).length;
  await mock("/log/say?chat=c-parity&text=Unseen");
  await mock("/say?topic=t1&text=After%20it");
  await within(await chat("Web client parity")).findByText("After it");
  expect(sentFrames(["log"])).toHaveLength(before);
});

test("shows a long chat's newest page, then the earlier ones", async () => {
  const { user } = await openApp("#/log/w-desk/c-long");
  const main = await chat("Spring migration");
  await waitFor(() => expect(shown()).toHaveLength(50));
  expect(shown()[0]).toBe("Migration step 71");
  const oldest = all(".log-chat .chat__item")[0];
  await user.click(within(main).getByRole("button", { name: "Show earlier messages" }));
  await waitFor(() => expect(shown()).toHaveLength(100));
  // The row the reader was at is the same element, which its place on screen is held by.
  expect(all(".log-chat .chat__item")[50]).toBe(oldest);
  // One that is refused says so, and can be asked for again.
  await mock("/fail?request=log.page&message=No");
  await user.click(within(main).getByRole("button", { name: "Show earlier messages" }));
  await screen.findByText("Earlier messages couldn't be read");
  await mock("/fail?request=log.page&clear");
  await user.click(await within(main).findByRole("button", { name: "Show earlier messages" }));
  await waitFor(() => expect(shown()).toHaveLength(120));
  expect(shown()[0]).toBe("Migration step 1");
  expect(within(main).queryByRole("button", { name: "Show earlier messages" })).toBeNull();
});

test("says as of when it shows a chat whose computer can't be reached, with its picture", async () => {
  await openApp("#/log/w-attic/c-attic");
  const main = await chat("Boiler schedule");
  await waitFor(() => expect(shown()).toEqual(["This is the dial", "Set it to 19 degrees."]));
  expect(within(main).getByText(/^attic can't be reached\. This is the chat as of /)).toBeInTheDocument();
  await waitFor(() => expect(main.querySelector(".tile img")).not.toBeNull());
  expect(asks("file").map((frame) => (frame.args as { offset: number }).offset)).toEqual([0, 40, 70]);
  await mock("/log/reach?worker=w-attic");
  await waitFor(() => expect(within(main).queryByText(/can't be reached/)).toBeNull());
});

test("a deleted chat's pictures go from this browser too, wherever it was deleted", async () => {
  const { store } = await openApp("#/log/w-attic/c-attic");
  const main = await chat("Boiler schedule");
  await waitFor(() => expect(main.querySelector(".tile img")).not.toBeNull());
  const id = store.log.draw("w-attic", "c-attic", { showThinking: true, showToolCalls: true, mode: "normal" })!.shown[0].blobs[0].id;
  await waitFor(async () => expect(await store.blobs.blob(id)).toBeDefined());
  store.flush();
  // Deleted while this browser was away, and closed as it learns of it.
  await mock("/log/delete?chat=c-attic&anew=1");
  history.replaceState(null, "", "/#/log/w-desk/c-parity");
  const { store: next } = await reloadApp();
  await waitFor(async () => expect(await next.blobs.blob(id)).toBeUndefined());
});

test("says it is catching up while the server has yet to come as far", async () => {
  await openApp("#/log/w-desk/c-parity");
  const main = await chat("Web client parity");
  await waitFor(() => expect(shown()).toHaveLength(3));
  expect(within(main).queryByText("Catching up")).toBeNull();
  await mock("/log/behind?worker=w-desk&on=1");
  await within(main).findByText("Catching up");
  // What is there stays.
  expect(shown()).toHaveLength(3);
  await mock("/log/behind?worker=w-desk&on=0");
  await waitFor(() => expect(within(main).queryByText("Catching up")).toBeNull());
});

test("opens a chat again from this device before the server answers", async () => {
  const { store } = await openApp("#/log/w-desk/c-parity");
  await waitFor(() => expect(shown()).toHaveLength(3));
  await chat("Web client parity");
  store.flush();
  for (const action of ["computers", "changes", "page", "chats"]) await mock(`/delay?request=log.${action}&ms=600000`);
  await reloadApp();
  await waitFor(() => expect(shown()).toEqual(["Bring the web client level", "3 tool callsBash ×2, Read · 1 failed", "It is level now."]));
  expect(await chat("Web client parity")).toBeInTheDocument();
});

test("tells a deleted chat, one that can't be read, and a list that can't", async () => {
  const { user } = await openApp("#/log/w-desk/c-parity", { before: () => mock("/fail?request=log.page&message=No") });
  await screen.findByText("This chat couldn't be read");
  await mock("/fail?request=log.page&clear");
  await user.click(screen.getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(shown()).toHaveLength(3));
  await mock("/log/delete?chat=c-parity");
  await screen.findByText("This chat was deleted");
  await openList(user);
  await waitFor(() => expect(rows()).toHaveLength(2));
});

test("offers to try again where the chats can't be listed, and forgets them with the pairing", async () => {
  const { user, store } = await openApp("#/", { before: () => mock("/fail?request=log.computers&message=The%20log%20is%20away") });
  await openList(user);
  await screen.findByText("The log is away");
  await mock("/fail?request=log.computers&clear");
  await user.click(screen.getByRole("button", { name: "Try again" }));
  await waitFor(() => expect(rows()).toHaveLength(3));
  store.flush();
  await store.unpair();
  expect(store.log.chats).toBeUndefined();
  const { keptLog } = await import("../model/storage");
  expect(await keptLog.load()).toBe("");
});

test("a chat deleted while this browser has no room is not kept as it was, and the save is tried again", async () => {
  const { store } = await openApp("#/log/w-desk/c-parity");
  await waitFor(() => expect(shown()).toHaveLength(3));
  const { keptLog } = await import("../model/storage");
  store.flush();
  await waitFor(async () => expect(await keptLog.load()).toContain("It is **level** now."));
  const put = vi.spyOn(IDBObjectStore.prototype, "put").mockImplementation(() => {
    throw new DOMException("No room", "QuotaExceededError");
  });
  await mock("/log/delete?chat=c-parity");
  await screen.findByText("This chat was deleted");
  const again = vi.spyOn(store, "scheduleSave");
  store.flush();
  await waitFor(() => expect(again).toHaveBeenCalledWith(60_000));
  expect(await keptLog.load()).toBe("");
  // Each try writes the whole book: none comes before its time, and the next pause is longer.
  const later = (ms: number) => vi.spyOn(Date, "now").mockReturnValue(performance.timeOrigin + performance.now() + ms);
  const saves = vi.spyOn(keptLog, "save");
  store.flush();
  expect(saves).not.toHaveBeenCalled();
  later(61_000);
  store.flush();
  await waitFor(() => expect(again).toHaveBeenCalledWith(120_000));
  put.mockRestore();
  later(182_000);
  store.flush();
  await waitFor(async () => expect(await keptLog.load()).toContain("Spring migration"));
  vi.mocked(Date.now).mockRestore();
  expect(await keptLog.load()).not.toContain("It is **level** now.");
});

test("calls a chat begun since the list was kept deleted only when the list says so", async () => {
  const { user, store } = await openApp("#/log/w-desk/c-parity");
  await openList(user);
  await waitFor(() => expect(rows()).toHaveLength(3));
  store.flush();
  const { keptLog } = await import("../model/storage");
  await waitFor(async () => expect(await keptLog.load()).toContain("Spring migration"));
  const actions = ["computers", "changes", "page", "chats"];
  for (const action of actions) await mock(`/fail?request=log.${action}&message=No`);
  history.replaceState(null, "", "/#/log/w-desk/c-new");
  await reloadApp();
  await screen.findByText("This chat couldn't be read");
  // Asked for again by itself, and refused again.
  const before = asks("computers").length;
  await waitFor(() => expect(asks("computers").length).toBeGreaterThan(before), { timeout: 5000 });
  await waitFor(() => expect(screen.getByText("This chat couldn't be read")).toBeInTheDocument());
  expect(screen.queryByText("This chat was deleted")).toBeNull();
  for (const action of actions) if (action !== "page") await mock(`/fail?request=log.${action}&clear`);
  await user.click(screen.getByRole("button", { name: "Try again" }));
  await screen.findByText("This chat was deleted");
});

test("a tab whose pairing another tab ended keeps nothing of the log again", async () => {
  const reload = vi.spyOn(location, "reload").mockImplementation(() => {});
  const { store } = await openApp("#/log/w-desk/c-parity");
  await waitFor(() => expect(shown()).toHaveLength(3));
  const { keptLog } = await import("../model/storage");
  // What the other tab does, on a page its host serves.
  localStorage.setItem("vendetta.drafts", "{}");
  window.dispatchEvent(new StorageEvent("storage", { key: "vendetta.drafts" }));
  expect(reload).not.toHaveBeenCalled();
  localStorage.removeItem("vendetta.credentials");
  await keptLog.clear();
  window.dispatchEvent(new StorageEvent("storage", { key: "vendetta.credentials" }));
  expect(reload).toHaveBeenCalledOnce();
  const save = vi.spyOn(keptLog, "save");
  store.flush();
  expect(save).not.toHaveBeenCalled();
  expect(await keptLog.load()).toBe("");
  reload.mockRestore();
});

test("tells a chat deleted where the log is read anew, and keeps nothing of it", async () => {
  const { store } = await openApp("#/log/w-desk/c-parity");
  await waitFor(() => expect(shown()).toHaveLength(3));
  store.flush();
  await mock("/log/delete?chat=c-parity&anew=1");
  await screen.findByText("This chat was deleted");
  expect(shown()).toHaveLength(0);
  store.flush();
  const { keptLog } = await import("../model/storage");
  await waitFor(async () => expect(await keptLog.load()).not.toContain("It is **level** now."));
  await reloadApp();
  await screen.findByText("This chat was deleted");
});

test("asks again by itself for what is new, once a refusal is over", async () => {
  await openApp("#/log/w-desk/c-parity");
  const main = await chat("Web client parity");
  await waitFor(() => expect(shown()).toHaveLength(3));
  await mock("/fail?request=log.changes&message=No");
  await mock("/log/say?chat=c-parity&text=Said%20meanwhile");
  await within(main).findByText(/The newest messages couldn't be read/);
  await mock("/fail?request=log.changes&clear");
  await waitFor(() => expect(shown().at(-1)).toBe("Said meanwhile"), { timeout: 5000 });
  expect(within(main).queryByText(/The newest messages couldn't be read/)).toBeNull();
});

/** The open chat's rows as if each were 100 px high, in a view of 500: its scroller, and where a row ends in the view. */
function laidOut(main: HTMLElement) {
  const box = main.querySelector<HTMLElement>(".chat__scroll")!;
  const rows = () => all(".log-chat .chat__item");
  Object.defineProperties(box, { scrollHeight: { get: () => rows().length * 100 }, clientHeight: { value: 500 } });
  const bottom = (el: Element) => (el.matches(".chat__item") ? (rows().indexOf(el as HTMLElement) + 1) * 100 - box.scrollTop : 0);
  const measured = vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return { top: 0, bottom: bottom(this) } as DOMRect;
  });
  return { box, measured, end: (text: string) => bottom(rows()[shown().indexOf(text)]) };
}

test("a chat read again keeps the reader's place, and one too far behind goes to its newest messages and says so", async () => {
  const { user } = await openApp("#/log/w-desk/c-long");
  const main = await chat("Spring migration");
  await waitFor(() => expect(shown()).toHaveLength(50));
  const { box, measured, end } = laidOut(main);
  box.scrollTop = 1000;
  fireEvent.scroll(box);
  expect(end("Migration step 82")).toBe(200);
  await mock("/log/say?chat=c-long&text=More&times=80&anew=1");
  await waitFor(() => expect(shown().at(-1)).toBe("More"));
  expect(shown().filter((text) => text === "More")).toHaveLength(80);
  expect(end("Migration step 82")).toBe(200);
  const moved = /moved to its newest messages/;
  expect(within(main).queryByText(moved)).toBeNull();

  await mock("/log/say?chat=c-long&text=Much%20more&times=2001&anew=1");
  await within(main).findByText(moved);
  expect(shown()).toEqual(Array(50).fill("Much more"));
  expect(box.scrollTop).toBe(5000);
  // So again while the last is still told.
  box.scrollTop = 1000;
  fireEvent.scroll(box);
  await mock("/log/say?chat=c-long&text=And%20more&times=2001&anew=1");
  await waitFor(() => expect(shown()).toEqual(Array(50).fill("And more")));
  expect(box.scrollTop).toBe(5000);
  within(main).getByText(moved);
  await user.click(within(main).getByRole("button", { name: "Show earlier messages" }));
  await waitFor(() => expect(shown()).toHaveLength(100));
  expect(within(main).queryByText(moved)).toBeNull();
  measured.mockRestore();
});

test("a gap the app fills by itself is refused without a word, and filled later", async () => {
  await openApp("#/log/w-desk/c-long");
  await waitFor(() => expect(shown()).toHaveLength(50));
  await mock("/fail?request=log.earlier&message=No");
  await mock("/log/say?chat=c-long&text=More&times=80&anew=1");
  const refused = () => asks("page").filter((frame) => (frame.args as { before?: number }).before !== undefined).length;
  // Asked again by itself, so the first was refused.
  await waitFor(() => expect(refused()).toBeGreaterThan(1), { timeout: 8000 });
  expect(screen.queryByText("Earlier messages couldn't be read")).toBeNull();
  await mock("/fail?request=log.earlier&clear");
  await waitFor(() => expect(shown().filter((text) => text === "More")).toHaveLength(80), { timeout: 8000 });
}, 30_000);

test("names a computer whose chats can't be read, until they can", async () => {
  const { user } = await openApp("#/", { before: () => mock("/log/fail?worker=w-desk&on=1") });
  await openList(user);
  await waitFor(() => expect(rows()).toHaveLength(1));
  await screen.findByText(/The chats on desk can't be read right now/);
  await mock("/log/fail?worker=w-desk&on=0");
  await waitFor(() => expect(rows()).toHaveLength(3), { timeout: 5000 });
  expect(screen.queryByText(/can't be read right now/)).toBeNull();
  // It breaks while the list is on screen, and nothing says that computers came or went.
  await mock("/log/fail?worker=w-desk&on=1");
  await screen.findByText(/The chats on desk can't be read right now/);
  expect(rows()).toHaveLength(3);
  await mock("/log/fail?worker=w-desk&on=0");
  await waitFor(() => expect(screen.queryByText(/can't be read right now/)).toBeNull(), { timeout: 5000 });
});

test("older messages move nothing the reader looks at, also under a line of calls that grows", async () => {
  const { user } = await openApp("#/log/w-desk/c-long", { before: () => mock("/log/calls?chat=c-long&n=70,71") });
  const main = await chat("Spring migration");
  await waitFor(() => expect(shown()).toHaveLength(50));
  expect(shown().slice(0, 2)).toEqual(["1 tool callBash", "Migration step 72"]);
  const { box, measured, end } = laidOut(main);
  box.scrollTop = 0;
  fireEvent.scroll(box);
  await user.click(within(main).getByRole("button", { name: "Show earlier messages" }));
  await waitFor(() => expect(shown().length).toBeGreaterThan(90));
  expect(shown()).toContain("2 tool callsBash ×2");
  expect(end("Migration step 72")).toBe(200);
  // Of thousands of rows it looks at a few.
  measured.mockClear();
  fireEvent.scroll(box);
  expect(measured.mock.calls.length).toBeLessThan(20);
  measured.mockRestore();
});
