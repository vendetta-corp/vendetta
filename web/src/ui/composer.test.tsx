// The composer while a turn runs: voice, the mic and Stop with nothing typed, then Queue beside Send;
// Send sends at once, an attachment leaves no Queue; idle, Send alone. Where each button sits and the
// strip's look: e2e/composer.spec.ts.
import { expect, test } from "vitest";
import { type Opened, all, go, mock, openApp, reloadApp, screen, sentFrames, strip, waitFor, within } from "../test/app";

const field = () => screen.getByRole("textbox", { name: "Message" });
/** The row's buttons, without its model and context figures. */
const buttons = () => all(".composer__row button:not(.composer__setting)").map((el) => el.getAttribute("aria-label") ?? el.textContent?.trim());
const send = () => within(document.querySelector<HTMLElement>(".composer__row")!).getByRole("button", { name: "Send" });
/** The queued messages as the message box counts them: one shows as itself, more on its strip. */
const queued = () => strip()?.textContent?.match(/\d+ queued/)?.[0] ?? (all(".queued__card").length ? `${all(".queued__card").length} queued` : "");

for (const size of [
  { name: "desktop", width: 1600, height: 1000 },
  { name: "phone", width: 390, height: 844 },
]) {
  test(`a running chat: voice, the mic and Stop, then Queue beside Send, which queues as Ctrl+Enter does (${size.name})`, async () => {
    const { user } = await openApp("#/topic/t1", size);
    await waitFor(() => expect(strip()).not.toBeNull());
    expect(buttons()).toEqual(["Attach", "Voice mode", "Record a voice message", "Stop"]);
    await user.type(field(), "after this");
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Queue for after this turn", "Send"]));
    const queue = screen.getByRole("button", { name: "Queue for after this turn" });
    expect(queue.getAttribute("title")).toMatch(/Queue for after this turn \((Ctrl|⌘)\+Enter\)/);
    // Send has no hidden menu.
    await user.pointer({ keys: "[MouseRight]", target: send() });
    expect(screen.queryAllByRole("menuitem")).toHaveLength(0);
    await user.click(queue);
    await waitFor(() => expect(field()).toHaveTextContent(/^$/));
    await waitFor(() => expect(queued()).toContain("1 queued"));
    expect(buttons()).toEqual(["Attach", "Voice mode", "Record a voice message", "Stop"]);
    await user.type(field(), "and this");
    await user.keyboard("{Control>}{Enter}{/Control}");
    await waitFor(() => expect(queued()).toContain("2 queued"));
    if (size.name === "desktop") {
      await user.type(field(), "by its key");
      await waitFor(() => expect(document.querySelector(".composer__row .composer__hints--queue .key-hint")?.textContent).toMatch(/^(Ctrl|⌘)\+Enter$/));
    }
  });

  test(`a running chat's Send sends at once; with an attachment there is no Queue (${size.name})`, async () => {
    const { user } = await openApp("#/topic/t1", size);
    await user.type(field(), "now, please");
    await user.click(send());
    await waitFor(() => expect(all(".message--owner").at(-1)).toHaveTextContent("now, please"));
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Voice mode", "Record a voice message", "Stop"]));
    const library = document.querySelector<HTMLInputElement>("input[type=file][accept='image/*,video/*']:not([capture])")!;
    // happy-dom decodes no photo; a video attaches as one does.
    await user.upload(library, new File([new Uint8Array(4096).fill(1)], "clip.mp4", { type: "video/mp4" }));
    await waitFor(() => expect(all(".tray__item")).toHaveLength(1));
    expect(buttons()).toEqual(["Attach", "Send"]);
  });

  test(`without transcription, a running chat's empty composer has Stop alone (${size.name})`, async () => {
    await openApp("#/topic/t1", { ...size, before: () => mock("/features?transcription=false") });
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Stop"]));
  });

  test(`an idle chat: voice and the mic, then Send alone, with no menu (${size.name})`, async () => {
    const { user } = await openApp("#/topic/t4", size);
    expect(buttons()).toEqual(["Attach", "Voice mode", "Record a voice message"]);
    await user.type(field(), "hello");
    await waitFor(() => expect(buttons()).toEqual(["Attach", "Send"]));
    await user.pointer({ keys: "[MouseRight]", target: send() });
    expect(screen.queryAllByRole("menuitem")).toHaveLength(0);
  });
}

const queueButton = () => screen.getByRole("button", { name: "Queue for after this turn" });
/** The messages the page asked the server to queue. */
const added = () => sentFrames(["queue"]).map((frame) => frame.text);
/** Holds the server's answers to queue changes until each `answer()`. */
function holdQueue(store: Opened["store"]) {
  const queue = store.queue.bind(store);
  const held: (() => void)[] = [];
  store.queue = async (...change) => {
    const outcome = await queue(...change);
    await new Promise<void>((resolve) => held.push(resolve));
    return outcome;
  };
  return async () => {
    await waitFor(() => expect(held).toHaveLength(1));
    held.pop()!();
  };
}

test("Queue keeps the words in the box until the server took them, and sends them once", async () => {
  const { user, store } = await openApp("#/topic/t1");
  const answer = holdQueue(store);
  await user.type(field(), "after this");
  await user.click(queueButton());
  expect(field()).toHaveTextContent(/^after this$/);
  expect(store.draft("t1")).toBe("after this");
  expect(queueButton()).toBeDisabled();
  expect(send()).toBeDisabled();
  await user.type(field(), "{Enter}");
  await user.keyboard("{Control>}{Enter}{/Control}");
  await answer();
  await waitFor(() => expect(field()).toHaveTextContent(/^$/));
  expect(store.draft("t1")).toBe("");
  expect(added()).toEqual(["after this"]);
  expect(sentFrames(["send"])).toHaveLength(0);

  // More typed before the answer: it stays as it is.
  await user.type(field(), "then this");
  await user.click(queueButton());
  await user.type(field(), " and that");
  await answer();
  await waitFor(() => expect(queueButton()).toBeEnabled());
  expect(field()).toHaveTextContent(/^then this and that$/);
  expect(store.draft("t1")).toBe("then this and that");

  // Left and opened again before the answer: the box lets go of it all the same.
  await user.click(queueButton());
  go("#/topic/t2");
  await waitFor(() => expect(screen.getByRole("main", { name: "Fix the HUD resize" })).toBeInTheDocument());
  go("#/topic/t1");
  await waitFor(() => expect(field()).toHaveTextContent(/^then this and that$/));
  await answer();
  await waitFor(() => expect(field()).toHaveTextContent(/^$/));
  expect(store.draft("t1")).toBe("");
});

test("a refused Queue leaves the box alone, with what was typed since", async () => {
  const { user, store } = await openApp("#/topic/t1");
  const answer = holdQueue(store);
  await mock("/fail?request=queue.add&message=The%20queue%20is%20full");
  await user.type(field(), "after this");
  await user.click(queueButton());
  await user.type(field(), " and that");
  await answer();
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent("The queue is full"));
  await waitFor(() => expect(queueButton()).toBeEnabled());
  expect(field()).toHaveTextContent(/^after this and that$/);
  expect(store.draft("t1")).toBe("after this and that");
});

test("a page that reloads before the server took a queued message still has its words", async () => {
  const { user } = await openApp("#/topic/t1", { delays: { "queue.add": 60_000 } });
  await user.type(field(), "after this");
  await user.click(queueButton());
  await waitFor(() => expect(added()).toEqual(["after this"]));
  await reloadApp();
  expect(field()).toHaveTextContent(/^after this$/);
});

test("a mouse's attach menu has no camera entry", async () => {
  const { user } = await openApp("#/topic/t4");
  await user.click(screen.getByRole("button", { name: "Attach" }));
  await waitFor(() => expect(screen.getAllByRole("menuitem").map((el) => el.textContent)).toEqual(["Photos", "File"]));
});
