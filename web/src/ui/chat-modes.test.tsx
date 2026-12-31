// The web chat's header switch, numbered question keys, queued cards and composer chips.
import { expect, test } from "vitest";
import { all, chatTitle, mock, openApp, screen, sentFrames, strip, waitFor, within } from "../test/app";

const header = () => within(document.querySelector<HTMLElement>(".chat__head")!);
const composerField = () => document.querySelector<HTMLElement>(".composer .composer__field")!;

test("the header's View switch moves between Reply, Normal and All, and the device keeps it", async () => {
  const { user } = await openApp("#/topic/t1");
  const group = await waitFor(() => header().getByRole("radiogroup", { name: "View" }));
  expect(within(group).getByRole("radio", { name: "Normal" })).toHaveAttribute("aria-checked", "true");
  await user.click(within(group).getByRole("radio", { name: "Reply" }));
  expect(within(group).getByRole("radio", { name: "Reply" })).toHaveAttribute("aria-checked", "true");
  // Reply shows the conversation alone: no tool lines.
  expect(document.querySelector(".tool-call")).toBeNull();
  await user.click(within(group).getByRole("radio", { name: "All" }));
  expect(localStorage.getItem("vendetta.chatMode")).toBe('"all"');
});

test("the header names the project beside the harness's logo, and the message box the model", async () => {
  await openApp("#/topic/t2");
  await waitFor(() => expect(document.querySelector(".chat__place")).toHaveTextContent(/^vendetta$/));
  expect(document.querySelector<HTMLElement>(".chat__place .provider-icon")).toHaveAccessibleName(/\S/);
  await waitFor(() => expect(document.querySelector(".composer__setting")).toHaveTextContent(/^GPT-5\.5 Codex · high/));
});

test("the newest question takes 1–9", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  const card = await waitFor(() => {
    const c = document.querySelector<HTMLElement>(".question");
    expect(c).not.toBeNull();
    return within(c!);
  });
  expect(card.getAllByRole("radio")[0].querySelector(".option__number")).toHaveTextContent("1");
  expect(document.querySelector(".question__keys")).toHaveTextContent("Ctrl+Enter");
  await user.keyboard("2");
  await waitFor(() => expect(frames).toHaveLength(1));
  expect(frames[0]).toMatchObject({ type: "press" });
  // Option 2 is the pick with index 1; the mock's button data ends in it.
  expect(frames[0].data).toMatch(/:pick-\d+:1$/);
});

test("a running chat's queued message shows at once on the message box, with a way to take one back", async () => {
  const { user } = await openApp("#/topic/t1");
  await waitFor(() => expect(composerField()).toBeTruthy());
  await user.type(composerField(), "later, please");
  await user.click(screen.getByRole("button", { name: "Queue for after this turn" }));
  const cards = await waitFor(() => {
    const list = screen.getByRole("list", { name: "Queued messages" });
    return within(list);
  });
  expect(cards.getByText("later, please")).toBeInTheDocument();
  await user.click(cards.getByRole("button", { name: "Remove queued message" }));
  await waitFor(() => expect(screen.queryByRole("list", { name: "Queued messages" })).toBeNull());
});

test("the model, effort and context under the composer are one button, which opens the agent's details and closes them again", async () => {
  const { user } = await openApp("#/topic/t1");
  const line = await screen.findByRole("button", { name: /^Opus 5\.5, xhigh, .*71% of the context used$/ });
  expect(line).toHaveTextContent(/^Opus 5\.5 · xhigh.*71%$/);
  expect(within(line).queryByRole("button")).toBeNull();
  const details = () => screen.queryByRole("dialog", { name: /^About / });
  // Any word of it is the same press.
  for (const word of [".composer__model", ".composer__effort", ".composer__context"]) {
    await user.click(line.querySelector(word)!);
    expect(details()).toBeInTheDocument();
    // Where the model and effort change.
    expect(await within(details()!).findByRole("combobox", { name: "Switch model" })).toBeInTheDocument();
    await user.click(line.querySelector(word)!);
    expect(details()).toBeNull();
  }
  await user.click(line);
  await user.keyboard("{Escape}");
  await waitFor(() => expect(details()).toBeNull());
  expect(line).toHaveFocus();
});

test("a harness that doesn't tell how much its model holds shows no figure", async () => {
  await openApp("#/topic/t3");
  await waitFor(() => expect(document.querySelector(".composer__setting")).toHaveTextContent(/^Sonnet 5 · medium/));
  expect(document.querySelector(".composer__context")).toBeNull();
});

test("Ctrl+Enter answers the recommended option and opens the next chat that needs the owner", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  await waitFor(() => expect(document.querySelector(".question")).not.toBeNull());
  await user.keyboard("{Control>}{Enter}{/Control}");
  await waitFor(() => expect(frames).toHaveLength(1));
  // Nothing focused: the recommended option, the first (index 0).
  expect(frames[0].data).toMatch(/:pick-\d+:0$/);
  await waitFor(() => expect(location.hash).not.toBe("#/topic/t2"));
});

test("Ctrl+Enter leaves a draft in the message box to the box", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  await waitFor(() => expect(document.querySelector(".question")).not.toBeNull());
  await user.type(composerField(), "a note");
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(frames).toHaveLength(0);
  expect(location.hash).toBe("#/topic/t2");
});

test("tool calls opened by All close again in Normal", async () => {
  const { user } = await openApp("#/topic/t4", { before: async () => void (await mock("/tool-parts?topic=t4&extra=1")) });
  const group = await waitFor(() => header().getByRole("radiogroup", { name: "View" }));
  await user.click(within(group).getByRole("radio", { name: "All" }));
  await waitFor(() => expect(all(".tool-call.is-open").length).toBeGreaterThan(0));
  await user.click(within(group).getByRole("radio", { name: "Normal" }));
  await waitFor(() => expect(all(".tool-call.is-open")).toHaveLength(0));
});

test("on a phone the View choice leads the chat's menu", async () => {
  const { user } = await openApp("#/topic/t1", { width: 390, height: 844 });
  await user.click(await waitFor(() => chatTitle()));
  await user.click(await screen.findByText("View: Reply"));
  expect(localStorage.getItem("vendetta.chatMode")).toBe('"reply"');
});

test("Ctrl+Enter in another field, such as the chat's search, does not answer", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  await waitFor(() => expect(document.querySelector(".question")).not.toBeNull());
  await user.click(header().getByRole("button", { name: "Search in chat" }));
  await user.keyboard("redis");
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(frames).toHaveLength(0);
  expect(location.hash).toBe("#/topic/t2");
});

test("Ctrl+Enter on a focused option answers that option, not the recommended one", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  const options = await waitFor(() => {
    const list = within(document.querySelector<HTMLElement>(".question")!).getAllByRole("radio");
    expect(list).toHaveLength(3);
    return list;
  });
  options[1].focus();
  await user.keyboard("{Control>}{Enter}{/Control}");
  await waitFor(() => expect(frames).toHaveLength(1));
  // The second option, as key 2 pressed it, and not the recommended one Ctrl+Enter takes on its own.
  expect(frames[0].data).toMatch(/:pick-\d+:1$/);
});

test("Ctrl+Enter does nothing with Shift, or with a draft in the box", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  await waitFor(() => expect(document.querySelector(".question")).not.toBeNull());
  await user.keyboard("{Control>}{Shift>}{Enter}{/Shift}{/Control}");
  expect(frames).toHaveLength(0);
  await user.type(composerField(), "a draft");
  (document.activeElement as HTMLElement).blur();
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(frames).toHaveLength(0);
  expect(location.hash).toBe("#/topic/t2");
});

test("Ctrl+Enter on a two-page question answers the page and stays in the chat", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t4", { before: async () => void (await mock("/ask?topic=t4")) });
  await waitFor(() => expect(document.querySelector(".question")).not.toBeNull());
  await user.keyboard("{Control>}{Enter}{/Control}");
  await waitFor(() => expect(frames).toHaveLength(1));
  expect(location.hash).toBe("#/topic/t4");
});

test("Ctrl+Enter does nothing while the chat's menu is open", async () => {
  const frames = sentFrames(["press"]);
  const { user } = await openApp("#/topic/t2");
  await waitFor(() => expect(document.querySelector(".question")).not.toBeNull());
  await user.click(chatTitle());
  await screen.findByRole("menu");
  (document.activeElement as HTMLElement | null)?.blur();
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(frames).toHaveLength(0);
  expect(location.hash).toBe("#/topic/t2");
});

const queueCards = () => within(screen.getByRole("list", { name: "Queued messages" }));
/** Queues a message on the open running chat, as the composer's Queue button does; the newest shows at once. */
async function queueMessage(user: Awaited<ReturnType<typeof openApp>>["user"], text: string) {
  await user.type(composerField(), text);
  await user.click(screen.getByRole("button", { name: "Queue for after this turn" }));
  await waitFor(() => expect(queueCards().getByText(text)).toBeInTheDocument());
}

test("an idle chat with a queue and a waiting prompt lists both in its strip, each with what it can still do", async () => {
  const { user } = await openApp("#/topic/t1");
  await waitFor(() => expect(composerField()).toBeTruthy());
  await queueMessage(user, "later, please");
  await mock("/state?topic=t1&state=idle");
  await mock("/receipt?topic=t1&receipt=waiting&cancellable");
  await waitFor(() => expect(strip()).toHaveTextContent("2 queued"));
  await user.click(strip()!);
  await waitFor(() => expect(screen.getByTestId("cancel-waiting")).toBeInTheDocument());
  expect(queueCards().getAllByRole("listitem")).toHaveLength(2);
  const later = queueCards().getByText("later, please").closest("li")!;
  expect(within(later).getByRole("button", { name: "Remove queued message" })).toBeInTheDocument();
});

test("of several queued messages the newest shows, and the strip opens them all in place", async () => {
  const { user } = await openApp("#/topic/t1");
  await waitFor(() => expect(composerField()).toBeTruthy());
  for (const text of ["one", "two", "three", "four"]) await queueMessage(user, text);
  const texts = () => queueCards().getAllByRole("listitem").map((el) => el.querySelector(".queued__text")?.textContent);
  expect(texts()).toEqual(["four"]);
  await waitFor(() => expect(strip()).toHaveTextContent("4 queued"));
  await user.click(strip()!);
  await waitFor(() => expect(texts()).toEqual(["one", "two", "three", "four"]));
  expect(screen.queryByRole("dialog")).toBeNull();
  // Beside its name, the order and Clear.
  await user.click(screen.getByRole("button", { name: "Reorder or clear…" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Queue" })).getByRole("button", { name: "Close" }));
  await user.click(strip()!);
  await waitFor(() => expect(texts()).toEqual(["four"]));
});

test("a waiting prompt's pressed Cancel frees again when the worker's state for it changes", async () => {
  const { user } = await openApp("#/topic/t1");
  await waitFor(() => expect(composerField()).toBeTruthy());
  await mock("/receipt?topic=t1&receipt=waiting&cancellable");
  const cancel = await screen.findByTestId("cancel-waiting");
  // The press goes unanswered, so the card stays pressed.
  await mock("/delay?request=press&ms=60000");
  await user.click(cancel);
  await waitFor(() => expect(screen.getByTestId("cancel-waiting")).toBeDisabled());
  // The prompt stops being cancellable and is again: the card is free.
  await mock("/receipt?topic=t1&receipt=waiting");
  await waitFor(() => expect(screen.queryByTestId("cancel-waiting")).toBeNull());
  await mock("/receipt?topic=t1&receipt=waiting&cancellable");
  await waitFor(() => expect(screen.getByTestId("cancel-waiting")).toBeEnabled());
});
