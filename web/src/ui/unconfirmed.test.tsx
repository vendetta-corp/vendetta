// Sends a connection never confirmed: each goes again under its own ID, which Vendetta runs once,
// at every connection, after a reload and a restart too, until it is seen to have arrived. A lost
// send's photo and a send pending across a reload in a real browser: e2e/unconfirmed.spec.ts.
import { expect, test } from "vitest";
import { MOCK, agentsSent, all, mock, online, openApp, reloadApp, screen, waitFor, within } from "../test/app";

const mine = (text: string) => all(".message--owner").filter((el) => el.textContent?.includes(text));
const heard = async (): Promise<string[]> => JSON.parse(await mock("/link")).heard;

async function send(user: Awaited<ReturnType<typeof openApp>>["user"], text: string) {
  await user.type(screen.getByRole("textbox", { name: "Message" }), text);
  await user.keyboard("{Enter}");
}

test("a send its connections dropped unread goes again until one takes it, and shows once", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock("/drop?request=send&times=2");
  await send(user, "Lost on the way");
  await waitFor(() => expect(mine("Lost on the way")[0]?.querySelector(".receipt")).toHaveTextContent(/^Read$/), { timeout: 20_000 });
  const ids = await heard();
  expect(ids).toEqual([ids[0], ids[0], ids[0]]);
  expect(mine("Lost on the way")).toHaveLength(1);
}, 30_000);

test("a send that ends each connection stops after three, holds up no other, and goes again as the owner says", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock("/drop?request=send&times=3");
  await send(user, "Too much");
  const mark = () => mine("Too much")[0]?.querySelector<HTMLElement>(".failed-mark");
  await waitFor(() => expect(mark()).toHaveTextContent("Not confirmed"), { timeout: 20_000 });
  await online();
  expect(await heard()).toHaveLength(3);
  await send(user, "And then");
  await waitFor(() => expect(mine("And then")[0]?.querySelector(".receipt")).toHaveTextContent(/^Read$/), { timeout: 15_000 });
  await user.click(mark()!);
  const dialog = await screen.findByRole("dialog", { name: "Send this again?" });
  await user.click(within(dialog).getByRole("button", { name: "Send again" }));
  await waitFor(() => expect(mine("Too much")[0]?.querySelector(".receipt")).toHaveTextContent(/^Read$/), { timeout: 15_000 });
}, 60_000);

test("a send whose answer the ended page never heard goes again as it opens, and runs once", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock("/drop?request=send&taken&times=2");
  await send(user, "The page ended");
  await waitFor(async () => expect(await heard()).not.toHaveLength(0));
  await reloadApp();
  await online();
  await waitFor(() => expect(mine("The page ended")[0]?.querySelector(".receipt")).toHaveTextContent(/^Read$/), { timeout: 15_000 });
  expect(mine("The page ended")).toHaveLength(1);
  expect(new Set(await heard()).size).toBe(1);
}, 30_000);

test("a send lost as the server restarted goes again, and shows once", async () => {
  const { user } = await openApp("#/topic/t4");
  await mock("/lost?hold");
  await send(user, "Before the restart");
  await waitFor(async () => expect(await heard()).toHaveLength(1));
  await mock("/lost");
  await waitFor(() => expect(mine("Before the restart")[0]?.querySelector(".receipt")).toHaveTextContent(/^Read$/), { timeout: 15_000 });
  expect(mine("Before the restart")).toHaveLength(1);
  expect(new Set(await heard()).size).toBe(1);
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

test("a send that may have arrived asks before it goes again", async () => {
  const { user, store } = await openApp("#/topic/t4");
  await mock("/drop?request=send&taken");
  await mock("/lost?forget");
  await mock("/link?deaf");
  await send(user, "Deploy it");
  await waitFor(async () => expect(JSON.parse(await mock("/link")).unread).toHaveLength(1));
  await mock("/link?clear");
  store.session!.reconnect();
  const mark = () => mine("Deploy it")[0].querySelector<HTMLElement>(".failed-mark")!;
  await waitFor(() => expect(mark()).toHaveTextContent("Not confirmed"), { timeout: 15_000 });
  await user.click(mark());
  const dialog = await screen.findByRole("dialog", { name: "Send this again?" });
  expect(dialog).toHaveTextContent(/may run twice/);
  await user.click(within(dialog).getByRole("button", { name: "Send again" }));
  await waitFor(() => expect(mine("Deploy it")[0].querySelector(".failed-mark")).toBeNull(), { timeout: 10_000 });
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
