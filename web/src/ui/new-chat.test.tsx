// The new chat screen: the message box on its own, Ephemeral in its head, menus for the project and
// what the agent runs on, Start, and To Master. Where its buttons sit, a voice
// note, and a pasted photo: e2e/new-chat.spec.ts.
import { act, render } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, test, vi } from "vitest";
import { type Opened, newAgent, all, launched, mock, newChatScreen, openApp, poll, recordId, screen, startSelecting, waitFor, within } from "../test/app";
import type { RequestOutcome } from "../model/store/types";

const chat = () => newChatScreen();

async function newChat(user: Opened["user"]) {
  await newAgent(user);
  await screen.findByRole("dialog", { name: "New agent" });
}

for (const size of [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1600, height: 1000 },
]) {
  describe(size.name, () => {
    test(`starts an ephemeral agent in the chosen project with the text as its first message (${size.name})`, async () => {
      const { user } = await openApp("#/", { width: size.width, height: size.height });
      await newChat(user);
      const field = chat().getByRole("textbox", { name: "First message" });
      // Focused, ready to type.
      await waitFor(() => expect(field).toHaveFocus());
      // Nothing typed: To Master and Start wait for text, the mic between them.
      expect(await chat().findByRole("button", { name: /^Start the (agent|manager) in / })).toBeDisabled();
      expect(chat().getByRole("button", { name: "Record a voice message" })).toBeInTheDocument();
      expect(chat().getByRole("button", { name: "Send to Master" })).toBeDisabled();
      // The project dropdown: Chats, first in its list; another is picked from it.
      await waitFor(() => expect(chat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: Chats"));
      await user.click(chat().getByRole("button", { name: /^Project: / }));
      await waitFor(() => expect(chat().getAllByRole("option")[0]).toHaveAccessibleName(/^Chats/));
      expect(chat().getAllByRole("option")[0]).toHaveTextContent("A new folder for each chat");
      await user.type(chat().getByRole("textbox", { name: "Find a project" }), "dot");
      await user.click(chat().getByRole("option", { name: /^dot/ }));
      await waitFor(() => expect(chat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: dot"));
      // Ephemeral is a switch, and the screen says when it goes.
      const timer = chat().getByRole("switch", { name: "Ephemeral" });
      expect(timer).toHaveAttribute("aria-checked", "false");
      await user.click(timer);
      expect(timer).toHaveAttribute("aria-checked", "true");
      expect(chat().getByRole("status")).toHaveTextContent(/^Deletes after 30 min idle$/);
      await user.click(field);
      await user.paste("Summarize the ");
      await user.keyboard("{Control>}b{/Control}");
      await user.paste("open");
      await user.keyboard("{Control>}b{/Control}");
      await user.paste(" issues");
      await waitFor(() => expect(chat().getByRole("button", { name: "Send to Master" })).toBeEnabled());
      // The menus show what it runs on, once that was read.
      await waitFor(() => expect(within(chat().getByRole("group", { name: "Agent" })).getAllByRole("button").map((b) => b.textContent)).toEqual([expect.stringMatching(/Claude/), expect.stringMatching(/^Claude on this computer$/), "Opus 5.5", "medium"]));
      await user.click(chat().getByRole("button", { name: "Start the agent in dot" }));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
      // happy-dom has no bold editing command: whether Ctrl+B made it bold is the browser's (e2e/rich-composer).
      await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("dot"), ephemeral: true, prompt: expect.stringMatching(/^Summarize the (\*\*open\*\*|open) issues$/) })]));
      // Its chat opens ephemeral: its menu offers to end that (the header carries no mark, as iOS's).
      const main = await screen.findByRole("main", { name: /New / }, { timeout: 10_000 });
      await waitFor(() => expect(main.querySelector(".chat__head")).not.toBeNull(), { timeout: 10_000 });
      await waitFor(async () => {
        await user.click(main.querySelector<HTMLElement>(".chat__about")!);
        expect(await screen.findByRole("menuitem", { name: "Not ephemeral" }, { timeout: 500 })).toBeInTheDocument();
      }, { timeout: 10_000 });
      await user.keyboard("{Escape}");
    });

    test(`To Master sends the text to the Master's chat and opens it (${size.name})`, async () => {
      // An older, exited Master chat listed first: the text goes to the current one.
      const { user } = await openApp("#/", { width: size.width, height: size.height, before: () => mock("/old-master") });
      await newChat(user);
      await user.click(chat().getByRole("textbox", { name: "First message" }));
      await user.paste("Remind me what is due this week");
      await user.click(chat().getByRole("button", { name: "Send to Master" }));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
      const master = await screen.findByRole("main", { name: "Master" });
      await waitFor(() => expect(all(".bubble--owner", master).at(-1)).toHaveTextContent(/^Remind me what is due this week$/));
      expect(await launched()).toEqual([]);
      await waitFor(() => expect(location.hash).toBe("#/topic/master"));
    });
  });
}

test("opened from a project, it starts there; a manager takes the text as its request; Cancel keeps the draft", async () => {
  const { user } = await openApp("#/project/homelab");
  const here = () => within(screen.getByRole("main", { name: "homelab" })).getAllByRole("button", { name: "New agent" })[0];
  await user.click(await waitFor(here));
  await waitFor(() => expect(chat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: homelab"));
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Upgrade the cluster");
  await user.click(chat().getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
  await user.click(here());
  await waitFor(() => expect(chat().getByRole("textbox", { name: "First message" })).toHaveTextContent(/^Upgrade the cluster$/));
  await user.click(chat().getByRole("button", { name: "Type: Agent" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /Manager/ }));
  const request = await chat().findByRole("textbox", { name: "Request" });
  // A manager's request starts a manager: To Master is for an agent's message.
  expect(chat().queryByRole("button", { name: "Send to Master" })).toBeNull();
  // Its model and effort, and beside them its team's, once what it can start with was read.
  expect(await within(chat().getByRole("group", { name: "Agent" })).findByRole("button", { name: "Model: Opus 5.5" })).toBeInTheDocument();
  expect(within(chat().getByRole("group", { name: "Its team" })).getByRole("button", { name: /^Team model: / })).toBeInTheDocument();
  // Shift+Enter is a new line; Enter starts it, as Enter sends in a chat.
  await user.click(request);
  await user.keyboard("{Shift>}{Enter}{/Shift}");
  await user.paste("today");
  expect(await launched()).toEqual([]);
  await user.keyboard("{Enter}");
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("homelab"), manager: true, task: "Upgrade the cluster\ntoday" })]), 15_000);
});

test("asks for the launch options on every opening, so a new model shows the next time", async () => {
  const { user, store } = await openApp();
  const options = store as unknown as { call: (tool: string, command: string) => Promise<unknown>; launchOptionsPending?: Promise<void> };
  // Connecting starts a read of its own: let it finish so the first opening asks anew rather than sharing it.
  await options.launchOptionsPending;
  const call = vi.spyOn(options, "call");
  // The request is answered before the dialog closes: an opening meanwhile shares it.
  const asked = async (times: number) => {
    await waitFor(() => expect(call.mock.calls.filter(([, command]) => command === "options")).toHaveLength(times));
    await options.launchOptionsPending;
  };
  for (const opening of [1, 2]) {
    await newChat(user);
    await asked(opening);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
  }
  await startSelecting(user);
  await user.click(await screen.findByRole("checkbox", { name: "Select Checkout copy" }));
  for (const opening of [3, 4]) {
    await user.click(within(screen.getByRole("toolbar", { name: "Selected agents" })).getByRole("button", { name: "New manager" }));
    const dialog = await screen.findByRole("dialog", { name: "New manager" });
    await asked(opening);
    await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "New manager" })).toBeNull());
  }
});

test.each(["New agent", "New manager"])("%s: a model picked before a newer list drops it stays picked, under Other…", async (screenName) => {
  const { user, store } = await openApp();
  type Answer = { kind: string; value: { providers: { models: { id: string; name: string }[] }[] } };
  const options = store as unknown as { call: (tool: string, command: string, ...rest: unknown[]) => Promise<Answer>; launchOptionsPending?: Promise<void>; refreshLaunchOptions: () => Promise<void> };
  await options.refreshLaunchOptions();
  // The opening's request is held until `answer`, which lists Opus 5.6 where Opus 5.5 was.
  let answer = () => {};
  const held = new Promise<void>((resolve) => (answer = resolve));
  const call = options.call.bind(options);
  vi.spyOn(options, "call").mockImplementation(async (tool, command, ...rest) => {
    const outcome = await call(tool, command, ...rest);
    if (command !== "options" || outcome.kind !== "done") return outcome;
    await held;
    const value = structuredClone(outcome.value);
    for (const model of value.providers.flatMap((p) => p.models)) if (model.id === "claude-opus-5-5") Object.assign(model, { id: "claude-opus-5-6", name: "Opus 5.6" });
    return { ...outcome, value };
  });
  if (screenName === "New agent") {
    await newChat(user);
  } else {
    await startSelecting(user);
    await user.click(await screen.findByRole("checkbox", { name: "Select Checkout copy" }));
    await user.click(within(screen.getByRole("toolbar", { name: "Selected agents" })).getByRole("button", { name: "New manager" }));
  }
  const dialog = within(await screen.findByRole("dialog", { name: screenName }));
  const openModels = async () => user.click(await dialog.findByRole("button", { name: /^Model: / }));
  await openModels();
  await user.click(await screen.findByRole("menuitemradio", { name: "Opus 5.5" }));
  // Named by the list, so with no field to type it.
  expect(dialog.queryByRole("textbox", { name: "Model name" })).toBeNull();
  answer();
  await options.launchOptionsPending;
  const typed = await dialog.findByRole("textbox", { name: "Model name" });
  expect(typed).toHaveValue("claude-opus-5-5");
  // Its menu keeps the name it was picked by.
  expect(dialog.getByRole("button", { name: "Model: Opus 5.5" })).toBeInTheDocument();
  await openModels();
  expect(await screen.findByRole("menuitemradio", { name: "Opus 5.6" })).not.toBeChecked();
  expect(screen.queryByRole("menuitemradio", { name: "Opus 5.5" })).toBeNull();
  expect(screen.getByRole("menuitemradio", { name: "Other…" })).toBeChecked();
  await user.keyboard("{Escape}");
  // Cleared to type another, the field stays.
  await user.clear(typed);
  expect(typed).toBeInTheDocument();
  expect(dialog.getByRole("button", { name: "Model: Other model" })).toBeInTheDocument();
});

test("the microphone says why it waits: over something written, and where nothing can start", async () => {
  const { user } = await openApp("#/project/kernel-notes");
  await user.click(within(await screen.findByRole("main", { name: "kernel-notes" })).getAllByRole("button", { name: "New agent" })[0]);
  await chat().findByRole("button", { name: "Host: mac-mini" });
  const mic = chat().getByRole("button", { name: "Record a voice message" });
  // Its default place refuses: a voice note starts there no more than words do.
  const refusal = "Can't start here: forge.example does not answer from mac-mini";
  expect(mic).toHaveAccessibleDescription(refusal);
  expect(mic).toHaveAttribute("aria-disabled", "true");
  mic.focus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(refusal));
  await user.type(chat().getByRole("textbox", { name: "First message" }), "Read the notes");
  expect(mic).toHaveAccessibleDescription("A voice note goes alone: clear the message to record one");
  expect(await launched()).toEqual([]);
});

test("a harness its place refuses holds Start and the microphone", async () => {
  const { user, store } = await openApp("#/project/homelab");
  await store.refreshLaunchOptions();
  // Every harness is off this host.
  const options = store.launchOptions!;
  store.launchOptions = { ...options, placement: { host: Object.fromEntries(options.providers.map((p) => [p.provider, { reason: "Nothing runs here" }])) } };
  store.changed();
  vi.spyOn(store, "refreshLaunchOptions").mockResolvedValue(undefined);
  await user.click(within(await screen.findByRole("main", { name: "homelab" })).getAllByRole("button", { name: "New agent" })[0]);
  await user.type(await chat().findByRole("textbox", { name: "First message" }), "Hello");
  await waitFor(() => expect(chat().getByTestId("new-chat-placement")).toHaveTextContent("Claude can't start here: Nothing runs here"));
  await waitFor(() => expect(chat().getByRole("button", { name: "Start the agent in homelab" })).toBeDisabled());
  await user.clear(chat().getByRole("textbox", { name: "First message" }));
  await waitFor(() => expect(chat().getByRole("button", { name: "Record a voice message" })).toHaveAccessibleDescription("Claude can't start here: Nothing runs here"));
});

const plan = () => new File(["Plan"], "plan.txt", { type: "text/plain" });
const picker = () => screen.getByRole("dialog", { name: /^New (agent|manager)$/ }).querySelector<HTMLInputElement>("input[type=file]:not([accept])")!;

test("a start whose answer never came keeps the message and its files", async () => {
  const { user, store } = await openApp("#/");
  const create = vi.spyOn(store, "createAgent").mockResolvedValue({ kind: "uncertain", message: "No answer" });
  await newChat(user);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Read the plan");
  await user.upload(picker(), plan());
  await user.click(await waitFor(() => {
    const start = chat().getByRole("button", { name: /^Start the agent in / });
    expect(start).toBeEnabled();
    return start;
  }));
  expect(await chat().findByRole("alert")).toHaveTextContent(/may have/i);
  expect(create).toHaveBeenCalledWith(expect.objectContaining({ prompt: "Read the plan", attachments: [expect.objectContaining({ fileName: "plan.txt" })] }));
  expect(chat().getByRole("textbox", { name: "First message" })).toHaveTextContent("Read the plan");
  expect(chat().getByLabelText("Attachments")).toBeInTheDocument();
  create.mockRestore();
});

test("a form closed while it starts gives back its message and files once that is refused; meanwhile it takes no more", async () => {
  const { user, store } = await openApp("#/");
  let answer!: (outcome: RequestOutcome) => void;
  const create = vi.spyOn(store, "createAgent").mockReturnValue(new Promise((done) => (answer = done)));
  await newChat(user);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Read the plan");
  await user.upload(picker(), plan());
  await user.click(await waitFor(() => {
    const start = chat().getByRole("button", { name: /^Start the agent in / });
    expect(start).toBeEnabled();
    return start;
  }));
  await waitFor(() => expect(chat().getByRole("button", { name: "Attach" })).toBeDisabled());
  await user.click(chat().getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
  answer({ kind: "failed", message: "Not now" });
  await create.mock.results[0].value;
  create.mockRestore();
  await newChat(user);
  expect(chat().getByRole("textbox", { name: "First message" })).toHaveTextContent("Read the plan");
  expect(chat().getByLabelText("Attachments")).toBeInTheDocument();
});

test("Start waits for a photo still being made ready", async () => {
  const { user } = await openApp("#/");
  let ready!: () => void;
  const picture = vi.fn(() => new Promise((_, unreadable) => (ready = () => unreadable(new Error("Not a photo")))));
  vi.stubGlobal("createImageBitmap", picture);
  await newChat(user);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("What is this?");
  const start = () => chat().getByRole("button", { name: /^Start the agent in / });
  await waitFor(() => expect(start()).toBeEnabled());
  await user.upload(picker(), new File(["p"], "cat.png", { type: "image/png" }));
  await waitFor(() => expect(start()).toBeDisabled());
  ready();
  await waitFor(() => expect(start()).toBeEnabled());
  vi.unstubAllGlobals();
});

/** Starts "Read the plan", in `project` when named, and closes the form before the answer; what gives the answer. */
async function closedWhileStarting(user: Opened["user"], store: Opened["store"], project?: string) {
  let answer!: (outcome: RequestOutcome) => void;
  const create = vi.spyOn(store, "createAgent").mockReturnValue(new Promise((done) => (answer = done)));
  await newChat(user);
  await user.click(chat().getByRole("button", { name: "Type: Agent" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /^Manager/ }));
  if (project) {
    await user.click(await chat().findByRole("button", { name: /^Project: / }));
    await user.click(await chat().findByRole("option", { name: new RegExp(`^${project}`) }));
  }
  await user.click(chat().getByRole("textbox", { name: "Request" }));
  await user.paste("Read the plan");
  await user.upload(picker(), plan());
  await user.click(await waitFor(() => {
    const start = chat().getByRole("button", { name: /^Start the manager in / });
    expect(start).toBeEnabled();
    return start;
  }));
  await user.click(await chat().findByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^New (agent|manager)$/ })).toBeNull());
  return async (outcome: RequestOutcome) => {
    answer(outcome);
    await create.mock.results[0].value;
    create.mockRestore();
  };
}

test("a start that succeeds after its form closed leaves the next form as it is", async () => {
  const { user, store } = await openApp("#/");
  const answer = await closedWhileStarting(user, store);
  await newChat(user);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Something else");
  await act(() => answer({ kind: "done", value: {} }));
  expect(chat().getByRole("textbox", { name: "First message" })).toHaveTextContent("Something else");
});

test("a start refused while another form is written keeps its words, files and kind for the form after", async () => {
  const { user, store } = await openApp("#/");
  const answer = await closedWhileStarting(user, store);
  await newChat(user);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Something");
  await answer({ kind: "failed", message: "Not now" });
  await user.paste(" else");
  expect(chat().getByRole("textbox", { name: "First message" })).toHaveTextContent("Something else");
  await user.click(chat().getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
  await newAgent(user);
  const field = await chat().findByRole("textbox", { name: "Request" });
  expect(field).toHaveTextContent(/Read the plan\s*Something else/);
  expect(chat().getByLabelText("Attachments")).toBeInTheDocument();
});

test("two picks made ready together say what did not fit", async () => {
  const { user } = await openApp("#/");
  await newChat(user);
  const files = (at: number) => Array.from({ length: 6 }, (_, i) => new File(["Plan"], `plan-${at}-${i}.txt`, { type: "text/plain" }));
  const input = picker();
  const both = [files(0), files(1)].map((list) => user.upload(input, list));
  await Promise.all(both);
  await waitFor(() => expect(chat().getByLabelText("Attachments").children).toHaveLength(10));
  expect(document.querySelector(".toast")).toHaveTextContent("Up to ten attachments at once.");
});

/** Starts "Read the plan" with a file and closes the form, the server still to answer. */
async function closedBeforeTheAnswer(user: Opened["user"], store: Opened["store"]) {
  let answer!: (outcome: RequestOutcome) => void;
  const real = store.call.bind(store);
  const call = vi.spyOn(store, "call").mockImplementation((kind, action, ...rest) => (action === "create" ? new Promise((done) => (answer = done)) : real(kind, action, ...rest)));
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Read the plan");
  await user.upload(picker(), plan());
  await user.click(await waitFor(() => {
    const start = chat().getByRole("button", { name: /^Start the agent in / });
    expect(start).toBeEnabled();
    return start;
  }));
  await waitFor(() => expect(answer).toBeDefined());
  await user.click(await chat().findByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New agent" })).toBeNull());
  return async (outcome: RequestOutcome) => {
    await act(async () => answer(outcome));
    call.mockRestore();
  };
}

test("a start answered after its form closed opens its chat only where nothing else was begun", async () => {
  const { user, store } = await openApp("#/");
  const show = vi.spyOn(store, "show").mockImplementation(() => {});
  await newChat(user);
  let answer = await closedBeforeTheAnswer(user, store);
  await answer({ kind: "done", value: { topic: "t-1" } });
  expect(show).toHaveBeenCalledWith({ kind: "topic", topic: "t-1" });
  show.mockClear();
  // Another form is being written.
  await newChat(user);
  answer = await closedBeforeTheAnswer(user, store);
  await newChat(user);
  await answer({ kind: "done", value: { topic: "t-2" } });
  expect(show).not.toHaveBeenCalled();
  await user.click(chat().getByRole("button", { name: "Cancel" }));
  // Its person went to another screen.
  await newChat(user);
  answer = await closedBeforeTheAnswer(user, store);
  location.hash = "#/settings";
  await answer({ kind: "done", value: { topic: "t-3" } });
  expect(show).not.toHaveBeenCalled();
  show.mockRestore();
});

test("a refused form comes back on its project", async () => {
  const { user, store } = await openApp("#/");
  const answer = await closedWhileStarting(user, store, "homelab");
  await answer({ kind: "failed", message: "Not now" });
  await newAgent(user);
  expect(await chat().findByRole("button", { name: "Start the manager in homelab" })).toBeInTheDocument();
});

test("a member's form shows and names nothing its team decides until that is read", async () => {
  const { store } = await openApp("#/");
  const { NewChat } = await import("./NewChat");
  const create = vi.spyOn(store, "createAgent").mockResolvedValue({ kind: "failed", message: "Not now" });
  let answer!: (read: Awaited<ReturnType<typeof store.teamChoices>>) => void;
  vi.spyOn(store, "teamChoices").mockReturnValueOnce(new Promise((done) => (answer = done)));
  const user = userEvent.setup();
  render(<NewChat project="homelab" inTeam="t2" onClose={() => {}} />);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Read the plan");
  const start = await chat().findByRole("button", { name: "Start the agent in homelab" });
  await waitFor(() => expect(start).toBeEnabled());
  expect(chat().getByRole("group", { name: "Model: loading" })).toBeInTheDocument();
  await user.click(start);
  await waitFor(() => expect(create).toHaveBeenCalledTimes(1));
  expect(create.mock.calls[0][0]).not.toHaveProperty("model");
  expect(create.mock.calls[0][0]).not.toHaveProperty("effort");
  await act(async () => answer({ choices: { claude: { model: "claude-haiku-5-5", effort: "max" } } }));
  expect(await chat().findByRole("button", { name: "Model: Haiku 5.5" })).toBeInTheDocument();
  expect(chat().getByRole("button", { name: "Effort: max" })).toBeInTheDocument();
  create.mockRestore();
});

test("a refused start in a manager's team joins it from the next form too", async () => {
  const { store } = await openApp("#/");
  const { NewChat } = await import("./NewChat");
  const create = vi.spyOn(store, "createAgent").mockResolvedValue({ kind: "failed", message: "Not now" });
  let answer!: (outcome: RequestOutcome) => void;
  create.mockReturnValueOnce(new Promise((done) => (answer = done)));
  const user = userEvent.setup();
  const team = render(<NewChat project="homelab" inTeam="t2" onClose={() => {}} />);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Read the plan");
  await user.click(await waitFor(() => {
    const start = chat().getByRole("button", { name: "Start the agent in homelab" });
    expect(start).toBeEnabled();
    return start;
  }));
  team.unmount();
  await act(async () => answer({ kind: "failed", message: "Not now" }));
  render(<NewChat onClose={() => {}} />);
  expect(chat().getByTestId("new-chat-in-team")).toBeInTheDocument();
  await user.click(await chat().findByRole("button", { name: "Start the agent in homelab" }));
  expect(create).toHaveBeenLastCalledWith(expect.objectContaining({ inTeam: "t2", prompt: "Read the plan" }));
  create.mockRestore();
});

test("a refused request leaves the team of a manager that is gone", async () => {
  const { store } = await openApp("#/");
  const { NewChat } = await import("./NewChat");
  let answer!: (outcome: RequestOutcome) => void;
  const create = vi.spyOn(store, "createAgent").mockReturnValueOnce(new Promise((done) => (answer = done)));
  const user = userEvent.setup();
  const team = render(<NewChat project="homelab" inTeam="t2" onClose={() => {}} />);
  await user.click(chat().getByRole("textbox", { name: "First message" }));
  await user.paste("Read the plan");
  await user.click(await waitFor(() => {
    const start = chat().getByRole("button", { name: "Start the agent in homelab" });
    expect(start).toBeEnabled();
    return start;
  }));
  team.unmount();
  const { t2, ...others } = store.state.topics;
  expect(t2).toBeDefined();
  store.state.topics = others;
  await act(async () => answer({ kind: "failed", message: "Its manager is gone" }));
  render(<NewChat onClose={() => {}} />);
  expect(await chat().findByRole("button", { name: "Start the agent in homelab" })).toBeEnabled();
  expect(chat().queryByTestId("new-chat-in-team")).toBeNull();
  create.mockRestore();
});

test("a form opened before it is connected reads the projects once it is", async () => {
  const { store } = await openApp("#/");
  const { NewChat } = await import("./NewChat");
  const online = store.link;
  store.link = { kind: "waiting", seconds: 1 };
  const read = vi.spyOn(store, "refreshProjects").mockResolvedValue();
  render(<NewChat onClose={() => {}} />);
  expect(read).toHaveBeenCalledTimes(1);
  act(() => {
    store.link = online;
    store.changed();
  });
  expect(read).toHaveBeenCalledTimes(2);
  read.mockRestore();
});

test("a page's own New agent stays an agent after a refused manager", async () => {
  const { user, store } = await openApp("#/");
  const answer = await closedWhileStarting(user, store);
  await answer({ kind: "failed", message: "Not now" });
  const { NewChat } = await import("./NewChat");
  render(<NewChat draft="Look at this page" onClose={() => {}} />);
  expect(chat().getByRole("textbox", { name: "First message" })).toHaveTextContent(/Look at this page/);
});
