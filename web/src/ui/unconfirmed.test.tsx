// Sends a dropped connection never confirmed: each goes again once on the next connection
// under its own ID, which Vendetta runs once; unanswered again, it fails, as on iOS, and
// Vendetta's copy, when it had one after all, takes the failure away. A lost send's photo
// and a send pending across a reload: e2e/unconfirmed.spec.ts.
import { expect, test } from "vitest";
import { MOCK, agentsSent, all, mock, online, openApp, screen, waitFor, within } from "../test/app";

const mine = (text: string) => all(".message--owner").filter((el) => el.textContent?.includes(text));
const heard = async (): Promise<string[]> => JSON.parse(await mock("/link")).heard;

async function send(user: Awaited<ReturnType<typeof openApp>>["user"], text: string) {
  await user.type(screen.getByRole("textbox", { name: "Message" }), text);
  await user.keyboard("{Enter}");
}

test("a send its connection dropped unread goes again once, and dropped again fails, Not confirmed", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock("/drop?request=send&times=2");
  await send(user, "Lost on the way");
  await waitFor(() => expect(mine("Lost on the way")[0]?.querySelector(".failed-mark")).toHaveTextContent("Not confirmed"), { timeout: 15_000 });
  const ids = await heard();
  expect(ids).toEqual([ids[0], ids[0]]);
  // The next connection has no copy: it stays failed, to send again or discard.
  await waitFor(async () => expect(JSON.parse(await mock("/link")).open).toBe(1));
  await online();
  expect(mine("Lost on the way")[0].querySelector(".failed-mark")).toHaveTextContent("Not confirmed");
  expect(mine("Lost on the way")).toHaveLength(1);
}, 30_000);

test("a voice note still being read as the page reconnects goes once it is read", async () => {
  const { store } = await openApp("#/topic/t4");
  // Its audio is read once the test says so.
  const data = new Blob(["audio"], { type: "audio/webm" });
  let read = () => {};
  const reading = new Promise<void>((resolve) => (read = resolve));
  const bytes = data.arrayBuffer.bind(data);
  data.arrayBuffer = () => reading.then(bytes);
  store.sendVoice("t4", { kind: "voice", mime: "audio/webm", data, fileName: "note.webm", duration: 2 });
  store.session!.reconnect();
  expect(store.link.kind).not.toBe("online");
  await online();
  const note = () => all(".message--owner").filter((el) => el.querySelector(".audio")).at(-1)!;
  expect(note().querySelector(".failed-mark")).toBeNull();
  read();
  await waitFor(() => expect(note().querySelector(".transcript")).toHaveTextContent("transcribed"), { timeout: 10_000 });
  expect(await heard()).toHaveLength(1);
}, 30_000);

test("a send Vendetta took before the connection dropped clears its failure once the copy arrives", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock("/drop?request=send&taken");
  await send(user, "Made it after all");
  await waitFor(() => expect(mine("Made it after all")[0]?.querySelector(".receipt")).toHaveTextContent(/^Read$/), { timeout: 15_000 });
  expect(mine("Made it after all")[0].querySelector(".failed-mark")).toBeNull();
  expect(mine("Made it after all")).toHaveLength(1);
  // It went again under its own ID, and Vendetta ran it once.
  const ids = await heard();
  expect(ids).toEqual([ids[0], ids[0]]);
}, 30_000);

test("Send again says a send may run twice once another server serves, from its mark and from its menu", async () => {
  const { user, store } = await openApp("#/topic/t4");
  await mock("/drop?request=send&times=2");
  await send(user, "Deploy it");
  const mark = () => mine("Deploy it")[0].querySelector<HTMLElement>(".failed-mark")!;
  await waitFor(() => expect(mark()).toHaveTextContent("Not confirmed"), { timeout: 15_000 });
  // Up again, which says who serves: from here the test does.
  await waitFor(async () => expect(JSON.parse(await mock("/link")).open).toBe(1));
  await online();
  const before = (await heard()).length;
  const menu = async () => {
    await user.pointer({ keys: "[MouseRight]", target: mine("Deploy it")[0].querySelector(".bubble")! });
    await user.click(await screen.findByRole("menuitem", { name: "Send again" }));
  };
  const asks = async (words: RegExp) => {
    const dialog = await screen.findByRole("dialog", { name: "Send this again?" });
    expect(dialog).toHaveTextContent(words);
    return within(dialog);
  };

  // On the server it went to, it runs once.
  await user.click(mark());
  await asks(/Sending it again is safe/);
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Send this again?" })).toBeNull());

  // On another, which never had its ID.
  store.direct = { id: "w1", name: "desk", url: "ws://desk", state: "linked" };
  await user.click(mark());
  await asks(/Check the chat first: sent again, it may run twice/);
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Send this again?" })).toBeNull());
  await menu();
  const again = await asks(/Check the chat first: sent again, it may run twice/);
  expect((await heard()).length).toBe(before);
  await user.click(again.getByRole("button", { name: "Send again" }));
  await waitFor(async () => expect((await heard()).length).toBe(before + 1));
}, 30_000);

test("one a second server refused still asks before it goes again, as the first may have run it", async () => {
  const { user, store } = await openApp("#/topic/t4");
  await mock("/drop?request=send&times=2");
  await send(user, "Deploy it once");
  const mark = () => mine("Deploy it once")[0].querySelector<HTMLElement>(".failed-mark")!;
  await waitFor(() => expect(mark()).toHaveTextContent("Not confirmed"), { timeout: 15_000 });
  // Up again, which says who serves: from here the test does.
  await waitFor(async () => expect(JSON.parse(await mock("/link")).open).toBe(1));
  await online();
  store.direct = { id: "w1", name: "desk", url: "ws://desk", state: "linked" };
  await mock("/fail?request=send&message=Unknown%20chat");
  const again = async () => {
    await user.click(mark());
    const dialog = await screen.findByRole("dialog", { name: "Send this again?" });
    expect(dialog).toHaveTextContent(/Check the chat first: sent again, it may run twice/);
    return within(dialog);
  };
  await user.click((await again()).getByRole("button", { name: "Send again" }));
  await waitFor(() => expect(mark()).toHaveTextContent("Unknown chat"));
  await again();
}, 30_000);

test("what was on its way when the owner unpaired never goes to the next server paired", async () => {
  const { user, store } = await openApp("#/topic/t4", { delays: { "agents.stop": 60_000 } });
  const stopped = store.stopAgent("t4");
  await mock("/drop?request=send");
  await send(user, "For the first server");
  await waitFor(() => expect(store.link.kind).not.toBe("online"));
  await store.unpair();
  expect(await stopped).toMatchObject({ kind: "uncertain" });
  store.connect(`${MOCK.replace(/^http/, "ws")}/v1`, { kind: "token", token: "mock-token" });
  await waitFor(() => expect(store.link.kind).toBe("online"), { timeout: 10_000 });
  // One sent now is heard after whatever the link sent as it came up.
  store.send("For the next one", "t4");
  await waitFor(async () => expect(await heard()).toHaveLength(2));
  expect(new Set(await heard()).size).toBe(2);
  expect(agentsSent("stop")).toHaveLength(1);
}, 30_000);
