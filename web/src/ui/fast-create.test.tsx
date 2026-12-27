// A new agent's chat opens as soon as Create replies, and shows its start until the agent
// is ready, played by the mock from fixtures/kit/fast_create.json: each phase, Retry, the
// composer queuing meanwhile, leaving and coming back, and Delete while it starts.
import { describe, expect, test } from "vitest";
import { type Opened, newAgent, agentsSent, all, mock, newChatScreen, openAbout, openApp, poll, screen, sentFrames, startNewChat, waitFor, within } from "../test/app";

/** The next starts' script: a fixture scenario, ms between its frames, a phase it stays in, and how long ago each phase began. */
const script = (params: Record<string, string | number>) => mock(`/start?${new URLSearchParams(Object.entries(params).map(([k, v]) => [k, String(v)]))}`);

const card = () => document.querySelector<HTMLElement>(".chat .start");
const chatEl = () => document.querySelector<HTMLElement>("main.chat")!;
const lastOwner = () => all(".bubble--owner", chatEl()).at(-1);
const lastAgent = () => all(".bubble--agent, .message--agent", chatEl()).at(-1);
const phase = (value: string) => waitFor(() => expect(card()).toHaveAttribute("data-phase", value));

async function create(user: Opened["user"], text = "Fix the failing test") {
  await newAgent(user);
  await startNewChat(user, { project: "dot", provider: "Claude", text });
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
}

for (const size of [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1440, height: 900 },
]) {
  describe(size.name, () => {
    const view = { width: size.width, height: size.height };

    test(`opens the chat at once with the first message waiting, then each phase until ready (${size.name})`, async () => {
      const { user } = await openApp("#/", view);
      // Each phase holds until the test moves it on, so none passes unseen.
      await script({ scenario: "ready", step: 200, hold: "launching" });
      await create(user);
      // Open at once, before the agent takes input: the owner's message waiting under the start.
      await waitFor(() => expect(location.hash).toMatch(/^#\/topic\/t\w+$/));
      await waitFor(() => expect(lastOwner()).toHaveTextContent(/^Fix the failing test$/));
      await phase("launching");
      expect(within(card()!).getByRole("status")).toHaveTextContent(/^Starting the agent…$/);
      expect(within(chatEl().querySelector<HTMLElement>(".chat__head")!).getByRole("img", { name: "Starting…" })).toBeInTheDocument();
      await script({ step: 200, hold: "waiting", go: 1 });
      await phase("waiting");
      expect(within(card()!).getByRole("status")).toHaveTextContent(/^Waiting for the agent to take input…$/);
      // The trust dialog in its terminal: what it asks.
      await script({ step: 200, hold: "needs_you", go: 1 });
      await phase("needs_you");
      expect(within(card()!).getByRole("status")).toHaveTextContent(/^Answer the prompt in its terminalClaude asks whether to trust this folder\.$/);
      // Ready: the start goes, the message is read, and the agent answers.
      await script({ step: 200, go: 1 });
      await waitFor(() => expect(card()).toBeNull(), { timeout: 10_000 });
      await waitFor(() => expect(lastAgent()).toHaveTextContent("On it."));
      expect(within(chatEl().querySelector<HTMLElement>(".chat__head")!).queryByRole("img", { name: "Starting…" })).toBeNull();
    });

    test(`needs you in the terminal, with its reason and its terminal a click away (${size.name})`, async () => {
      const { user } = await openApp("#/", view);
      await script({ scenario: "ready", step: 300, hold: "needs_you" });
      await create(user);
      await phase("needs_you");
      expect(card()!.querySelector(".start__title")).toHaveTextContent(/^Answer the prompt in its terminal$/);
      expect(card()!.querySelector(".start__detail")).toHaveTextContent(/^Claude asks whether to trust this folder\.$/);
      expect(card()).toHaveClass("tone-ask");
      expect(card()!.querySelector(".start-mark .spin")).not.toBeNull();
      // Its terminal, read while it starts.
      await user.click(within(card()!).getByRole("button", { name: "Open terminal" }));
      await waitFor(() => expect(screen.getAllByLabelText("Terminal snapshot").some((el) => el.textContent?.includes("bun test"))).toBe(true));
    });

    test(`says when a start takes longer than usual (${size.name})`, async () => {
      const { user } = await openApp("#/", view);
      // The phase began 25 s ago: longer than the kit's 20 s.
      await script({ scenario: "starting", age: 25_000 });
      await create(user);
      await waitFor(() => expect(card()?.querySelector(".start__title")).toHaveTextContent(/^Starting the agent…$/));
      await waitFor(() => expect(card()!.querySelector(".start__detail")).toHaveTextContent(/^This is taking longer than usual\.$/));
    });

    test(`a failed start says why and Retry starts it again in the same chat (${size.name})`, async () => {
      const retries = agentsSent("retry");
      const { user } = await openApp("#/", view);
      await script({ scenario: "failed", step: 300 });
      await create(user);
      await waitFor(() => expect(location.hash).toMatch(/^#\/topic\//));
      const hash = location.hash;
      await phase("failed");
      expect(card()!.querySelector(".start__title")).toHaveTextContent(/^The agent didn't start$/);
      expect(card()!.querySelector(".start__detail")).toHaveTextContent(/^The agent exited before it took input\.$/);
      // No auto-delete countdown while it offers Retry, in its info window or its row.
      expect((await openAbout(user, chatEl().getAttribute("aria-label")!)).querySelector(".deletes-in")).toBeNull();
      await user.keyboard("{Escape}");
      await waitFor(() => expect(document.querySelector(".about, dialog[open]")).toBeNull());
      expect(all(".row").filter((el) => /New claude/i.test(el.textContent ?? "")).every((el) => !el.querySelector(".row__deletes"))).toBe(true);
      // The first message still waits for the retry.
      expect(lastOwner()).toHaveTextContent(/^Fix the failing test$/);
      await script({ step: 900 });
      await user.click(within(card()!).getByRole("button", { name: "Retry" }));
      await poll(() => [...retries], (r) => expect(r).toEqual([{ topic: hash.split("/").pop() }]));
      await phase("launching");
      expect(within(card()!).queryByRole("button", { name: "Retry" })).toBeNull();
      expect(location.hash).toBe(hash);
      await waitFor(() => expect(card()).toBeNull(), { timeout: 10_000 });
      await waitFor(() => expect(lastAgent()).toHaveTextContent("On it."));
    });
  });
}

test("the composer queues while the agent starts, and the queue goes after its first turn", async () => {
  const sends = sentFrames(["send"]);
  const { user } = await openApp();
  await script({ scenario: "ready", step: 300, hold: "waiting" });
  await create(user);
  await phase("waiting");
  const chat = () => within(chatEl());
  const field = await chat().findByRole("textbox", { name: "Queue a message" });
  // No Send while it starts: Queue, which Enter presses too.
  await user.click(field);
  await user.paste("Then run the linter");
  expect(chat().queryByRole("button", { name: "Send" })).toBeNull();
  expect(chat().queryByRole("button", { name: "Attach" })).toBeNull();
  expect(chat().getByRole("button", { name: "Queue" })).toBeEnabled();
  await user.keyboard("{Enter}");
  const queued = () => within(chat().getByRole("list", { name: "Queued messages" })).getAllByRole("listitem").map((el) => el.querySelector(".queued__text")?.textContent);
  await waitFor(() => expect(queued()).toEqual(["Then run the linter"]));
  await user.paste("And the formatter");
  await user.click(chat().getByRole("button", { name: "Queue" }));
  // The newest shows, and the strip counts and opens them all.
  await user.click(await chat().findByRole("button", { name: /: 2 queued$/ }));
  await waitFor(() => expect(queued()).toEqual(["Then run the linter", "And the formatter"]));
  // Nothing was sent: the queue holds both, and goes on once the agent's first turn is done.
  expect([...sends]).toEqual([]);
  await script({ step: 300, go: 1 });
  await waitFor(() => expect(all(".bubble--owner", chatEl()).some((el) => el.textContent?.includes("Then run the linter"))).toBe(true), { timeout: 15_000 });
});

const startingRow = (scope: ParentNode = document) => all(".row", scope).find((el) => /New claude/i.test(el.textContent ?? ""));

test("leaving a starting chat keeps it starting in the list, and coming back shows it", async () => {
  const { user } = await openApp();
  await script({ scenario: "ready", step: 300, hold: "needs_you" });
  await create(user);
  await phase("needs_you");
  // Escape leaves the message box, then the chat.
  await user.keyboard("{Escape}");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(location.hash).not.toMatch(/^#\/topic\//));
  const dot = () => screen.getByRole("region", { name: "dot" });
  // The row's mark says it, in words to hover and to a screen reader.
  await waitFor(() => expect(startingRow(dot())?.querySelector(".start-icon")).toHaveAccessibleName("Answer the prompt in its terminal"));
  expect(startingRow(dot())!.querySelector(".start-icon")).toHaveAttribute("data-phase", "needs_you");
  await user.click(startingRow(dot())!.querySelector<HTMLElement>(".row__link")!);
  await phase("needs_you");
});

test("the list row's mark names each start as its chat words it", async () => {
  const { user } = await openApp("#/", { width: 390, height: 844 });
  await script({ scenario: "failed", step: 300 });
  await create(user, "Look at the logs");
  await phase("failed");
  // Back to the projects, and into the new agent's.
  history.back();
  await waitFor(() => expect(location.hash).not.toMatch(/^#\/topic\//));
  await user.click(await waitFor(() => document.querySelector<HTMLElement>('a[href="#/project/dot"]')!));
  await waitFor(() => expect(startingRow()?.querySelector(".start-icon")).toHaveAccessibleName("The agent didn't start"));
  expect(startingRow()!.querySelector(".start-icon")).toHaveClass("tone-alarm");
});

test("Delete removes a starting chat at once, and its first message never goes", async () => {
  const { user } = await openApp();
  await script({ scenario: "ready", step: 300, hold: "waiting" });
  await create(user);
  await phase("waiting");
  const topic = location.hash.split("/").pop()!;
  // Interrupt stays first, unavailable while it starts, and Stop stays; Delete ends it.
  await user.click(chatEl().querySelector<HTMLElement>(".chat__about")!);
  const remove = await screen.findByRole("menuitem", { name: "Delete agent and chat…" });
  expect(screen.getByRole("menuitem", { name: "Interrupt" })).toBeDisabled();
  expect(screen.getByRole("menuitem", { name: "Stop agent" })).toBeInTheDocument();
  await user.click(remove);
  await user.click(within(await screen.findByRole("dialog")).getByRole("button", { name: /^Delete/ }));
  await poll(async () => (JSON.parse(await mock("/deletes")) as { topic?: string }[]).map((d) => d.topic), (d) => expect(d).toContain(topic));
  await waitFor(() => expect(startingRow(document.querySelector(".sidebar")!)).toBeUndefined());
  expect(await within(chatEl()).findByText("This chat is gone")).toBeInTheDocument();
});

test("a manager's chat opens at once and says the manager is starting", async () => {
  const { user } = await openApp("#/project/homelab");
  await script({ scenario: "manager", step: 1500 });
  await user.click(within(screen.getByRole("main", { name: "homelab" })).getAllByRole("button", { name: "New agent" })[0]);
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: "Type: Agent" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /Manager/ }));
  await user.click(await chat.findByRole("textbox", { name: "Request" }));
  await user.paste("Upgrade the cluster");
  await waitFor(() => expect(chat.getByRole("button", { name: "Start the manager in homelab" })).toBeEnabled());
  await user.click(chat.getByRole("button", { name: "Start the manager in homelab" }));
  await waitFor(() => expect(card()?.querySelector(".start__title")).toHaveTextContent(/^Starting the manager…$/));
  await waitFor(() => expect(card()).toBeNull(), { timeout: 10_000 });
  await waitFor(() => expect(all(".message", chatEl()).at(-1)).toHaveTextContent("Upgrade the cluster"));
});
