// An agent whose host, sandbox or share is out of reach hears nothing: no screen offers an answer it would not get.
import { expect, test } from "vitest";
import { all, go, mock, openAbout, openApp, row, screen, sentFrames, strip, waitFor, within } from "../test/app";

const home = () => screen.getByRole("main", { name: "Home" });
const card = (title: string) => home().querySelector<HTMLElement>(`.ask-card[aria-label^="${title}"]`)!;
const buttons = (root: HTMLElement) => within(root).getAllByRole("button").map((b) => b.textContent?.trim());

test("Home: a chat whose sandbox is down shows Unknown and why, with Open alone", async () => {
  await openApp("#/");
  await mock("/command-approval?topic=t9");
  await waitFor(() => expect(buttons(card("Pantry sync"))).toEqual(["Allow once", "Deny"]));
  await mock("/sandbox?name=groceries&state=stopped");
  await waitFor(() => expect(within(card("Pantry sync")).getByRole("img", { name: "Unknown" })).toBeInTheDocument());
  expect(card("Pantry sync").querySelector(".ask-card__says")).toHaveTextContent(/^groceries is stopped$/);
  expect(buttons(card("Pantry sync"))).toEqual(["Open"]);
});

test("a voice link to a chat whose sandbox is down talks to nobody", async () => {
  const { store } = await openApp("#/");
  await mock("/sandbox?name=groceries&state=stopped");
  await waitFor(() => expect(within(row("Pantry sync")).getByRole("img", { name: "Unknown" })).toBeInTheDocument());
  go("#/voice/t9");
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^Pantry sync can't hear you now$/));
  expect(location.hash).toBe("#/topic/t9");
  expect(store.voiceMode).toBeUndefined();
});

test("a chat that goes out of reach while voice mode is on keeps its End in sight", async () => {
  const { user, store } = await openApp("#/voice/t9");
  const panel = () => document.querySelector<HTMLElement>(".chat .voice-panel");
  await waitFor(() => expect(panel()).not.toBeNull());
  await mock("/sandbox?name=groceries&state=stopped");
  await waitFor(() => expect(strip()).toHaveTextContent("groceries is stopped"));
  await user.click(within(panel()!).getByRole("button", { name: "End voice mode" }));
  expect(store.voiceMode).toBeUndefined();
  expect(screen.getByText("This chat is read-only until groceries runs again.")).toBeInTheDocument();
});

test("Home: a question answered in words or over several pages has Open", async () => {
  await openApp("#/");
  for (const question of ["release", "form"]) {
    await mock(`/ask?topic=t9&question=${question}`);
    await waitFor(() => expect(card("Pantry sync")).toHaveTextContent(question === "form" ? "Which team should the issue go to?" : "Where should the release go first?"));
    expect(buttons(card("Pantry sync"))).toEqual(["Open"]);
  }
});

test("a chat whose sandbox is down takes no answer, reply or message, and says why", async () => {
  const { user } = await openApp("#/topic/t9");
  await mock("/ask?topic=t9&question=release");
  await waitFor(() => expect(all(".question .option__number")).not.toHaveLength(0));
  expect(document.querySelector(".question")).toHaveClass("is-asking", "tone-ask");
  await mock("/sandbox?name=groceries&state=updating");
  await waitFor(() => expect(strip()).toHaveTextContent("groceries is updating"));
  expect(document.querySelector(".question")).not.toHaveClass("is-asking");
  for (const option of within(document.querySelector<HTMLElement>(".question")!).getAllByRole("radio")) expect(option).toBeDisabled();
  expect(all(".question .option__number")).toHaveLength(0);
  expect(screen.getByText("This chat is read-only until groceries runs again.")).toBeInTheDocument();
  expect(screen.queryByRole("textbox", { name: "Message" })).toBeNull();
  expect(within(document.querySelector<HTMLElement>(".chat__column")!).queryAllByRole("button", { name: "Reply" })).toHaveLength(0);
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(sentFrames(["press", "send"])).toHaveLength(0);
});

test("an ended chat's message starts its stopped sandbox again, and none that can't run", async () => {
  await openApp("#/topic/t9");
  await mock("/state?topic=t9&state=exited");
  await mock(`/sandbox?name=groceries&state=stopped&reason=${encodeURIComponent("groceries ran out of its 8 GB of memory")}`);
  await waitFor(() => expect(strip()).toHaveTextContent(/^groceries is stopped$/));
  expect(screen.getByText("groceries ran out of its 8 GB of memory. A message starts it again.")).toBeInTheDocument();
  expect(screen.getByRole("textbox", { name: "Message" })).toBeInTheDocument();
  await mock(`/sandbox?name=groceries&state=unavailable&reason=${encodeURIComponent("podman isn't running on desk")}`);
  await waitFor(() => expect(strip()).toHaveTextContent(/^groceries is not running$/));
  expect(screen.getByText("podman isn't running on desk. This chat is read-only until groceries runs again.")).toBeInTheDocument();
  expect(screen.queryByRole("textbox", { name: "Message" })).toBeNull();
});

test("while its sandbox is down a chat's plan takes no reply and its secret request no answer", async () => {
  const { user } = await openApp("#/topic/t9");
  const chat = () => document.querySelector<HTMLElement>(".chat__column")!;
  const plan = () => within(chat()).queryAllByRole("button", { name: /^Reply to / });
  await mock("/progress?topic=t9&plan=1");
  await mock("/progress?topic=t9&step=0");
  await mock("/secret?kind=ask&topic=t9");
  const card = await screen.findByTestId("secret-card");
  expect(within(card).getByRole("group", { name: "Answer" })).toBeInTheDocument();
  expect(within(card).getByTestId("secret-ask-input")).toBeInTheDocument();
  expect(card).toHaveClass("is-asking", "tone-alarm");
  await user.click(strip()!);
  await waitFor(() => expect(plan()).not.toHaveLength(0));
  await mock("/sandbox?name=groceries&state=stopped");
  await waitFor(() => expect(within(card).queryByRole("group", { name: "Answer" })).toBeNull());
  expect(within(card).queryByTestId("secret-ask-input")).toBeNull();
  expect(card).not.toHaveClass("is-asking");
  expect(within(card).getByTestId("secret-title")).toBeInTheDocument();
  expect(plan()).toHaveLength(0);
});

test("while its sandbox is down a chat's menus and window offer nothing its agent would have to do", async () => {
  const { user } = await openApp("#/topic/t9");
  const main = () => screen.getByRole("main", { name: "Pantry sync" });
  const items = async (open: () => Promise<void>) => {
    await open();
    const names = (await screen.findAllByRole("menuitem")).map((item) => item.textContent ?? "");
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryAllByRole("menuitem")).toHaveLength(0));
    return names;
  };
  const bar = () => items(() => user.click(within(main()).getByRole("button", { name: /^More/ })));
  const listed = () => items(() => user.pointer({ keys: "[MouseRight]", target: row("Pantry sync") }));
  const window = async () => {
    const buttons = within(await openAbout(user, "Pantry sync")).queryAllByRole("button", { name: /^(Restart|Stop agent)$/ }).map((b) => b.textContent);
    await user.keyboard("{Escape}");
    return buttons;
  };
  const acts = /Restart|Stop|Interrupt|View terminal|Rename|Delete/;
  expect((await bar()).filter((name) => acts.test(name))).toHaveLength(6);
  expect((await listed()).filter((name) => acts.test(name))).toHaveLength(5);
  expect(await window()).toEqual(["Restart", "Stop agent"]);
  await mock("/sandbox?name=groceries&state=unreachable");
  await waitFor(() => expect(strip()).toHaveTextContent("groceries is unreachable"));
  const left = [...(await bar()), ...(await listed())];
  expect(left.filter((name) => acts.test(name))).toEqual([]);
  expect(left.filter((name) => name.startsWith("Mute"))).toHaveLength(2);
  expect(await window()).toEqual([]);
});

test("an approval only its terminal answers says so while its agent waits here", async () => {
  await openApp("#/topic/t9");
  await mock("/state?topic=t9&state=approval");
  await waitFor(() => expect(screen.getByText("Answer it in the agent's terminal. Messages you send wait until its call is done.")).toBeInTheDocument());
  await mock("/sandbox?name=groceries&state=unreachable");
  await waitFor(() => expect(screen.queryByText("Answer it in the agent's terminal. Messages you send wait until its call is done.")).toBeNull());
});

test("another person's approval is theirs to give, and never asks for their agent's terminal", async () => {
  await openApp("#/topic/ts1", { before: () => mock("/sharing?on") });
  try {
    await mock("/state?topic=ts1&state=approval");
    await waitFor(() => expect(strip()).toHaveTextContent("Waiting for Ana's approval"));
    expect(screen.queryByText("Answer it in the agent's terminal. Messages you send wait until its call is done.")).toBeNull();
  } finally {
    await mock("/sharing?off");
  }
});

test("Overview: a card out of reach has no Terminal, Stop or Force stop", async () => {
  await openApp("#/p/dashboard/overview");
  const pantry = () => within(screen.getByRole("group", { name: "Pantry sync" }));
  await waitFor(() => expect(pantry().getByRole("button", { name: "Stop Pantry sync" })).toBeInTheDocument());
  expect(pantry().getByRole("button", { name: "Terminal of Pantry sync" })).toBeInTheDocument();
  await mock("/sandbox?name=groceries&state=unreachable");
  await waitFor(() => expect(pantry().queryByRole("button", { name: "Stop Pantry sync" })).toBeNull());
  expect(pantry().queryByRole("button", { name: "Terminal of Pantry sync" })).toBeNull();
  expect(pantry().getByRole("button", { name: "Open Pantry sync" })).toBeInTheDocument();
});

test("Overview: a card whose agent has no chat here shows what the Overview says it asks", async () => {
  await openApp("#/p/dashboard/overview");
  const { AgentCard } = await import("./plugin/AgentCard");
  const { render } = await import("@testing-library/react");
  const none = () => undefined;
  const agent = { id: "x", title: "Elsewhere", state: "approval", detail: "Bash: cargo publish", project: "", provider: "claude", updated_ms: Date.now(), topic: "gone" } as unknown as Parameters<typeof AgentCard>[0]["agent"];
  const { container } = render(<AgentCard agent={agent} cardKey="x" answers={false} actions={[]} focused={false} onFocus={none} onConfirm={none} onAnswered={none} onAction={none} />);
  expect(container.querySelector(".dash-card__line")).toHaveTextContent(/^Bash: cargo publish$/);
});
