// Group chats against the mock's (mock/groups.ts): who wrote what, how each ask stands, its agents, making one, and
// nothing of it with the switch off. What an ask offers and says is the kit's (crates/kit/tests/group.rs); from making
// one to a reply in a browser: e2e/group.spec.ts.
import { afterEach, expect, test, vi } from "vitest";
import type { Recorder as Mic } from "../model/recorder";
import { type Opened, agentsSent, all, chatTitle, main, mock, newAgent, openApp, screen, sentFrames, strip, waitFor, within } from "../test/app";

/** Opens the mock's group `show` names, as this app sees it. */
const openGroup = (show: string, topic = `group-${show}`) => openApp(`#/topic/${topic}`, { before: async () => void (await mock(`/groups?show=${show}`)) });
afterEach(() => void vi.restoreAllMocks());
const field = () => screen.getByRole("textbox", { name: "Message" });
const writers = () => all(".chat__scroll .writer__name").map((el) => el.textContent);
const notices = () => all(".chat__scroll .quiet-line").map((el) => el.textContent?.trim());
const asks = () => all(".ask-line__words").map((el) => el.textContent);
const note = () => document.querySelector(".composer__note")?.textContent ?? "";
const dialog = (name: string) => screen.findByRole("dialog", { name }).then((el) => within(el));
async function agents(user: Opened["user"], name: string) {
  await user.click(chatTitle(name));
  await user.click(await screen.findByRole("menuitem", { name: "Agents and people" }));
  return dialog("Agents and people");
}

test("names who wrote each run of messages, and says who joined and left as sentences", async () => {
  await openGroup("plain");
  await waitFor(() => expect(writers()).toEqual(["Copy", "Photos"]));
  expect(notices()).toEqual(["Copy joined", "Photos joined"]);
  expect(all(".chat__scroll a.writer").map((el) => el.getAttribute("href"))).toEqual(["#/topic/t4", "#/topic/t5"]);
  expect(document.querySelector(".chat__scroll")).not.toHaveTextContent("can't be shown");
  expect(asks()).toEqual([]);
});

test("each ask says how it stands with its buttons: let it answer, take one back, send it again", async () => {
  const { user } = await openGroup("full");
  await waitFor(() => expect(asks().length).toBeGreaterThan(5));
  const line = (words: RegExp) => within(all(".ask-line").find((el) => words.test(el.querySelector(".ask-line__words")!.textContent!))!);
  await user.click(line(/^Search asks Release/).getByRole("button", { name: "Let it answer: Release" }));
  expect(agentsSent("group_ask_again").at(-1)).toMatchObject({ topic: "group-full", no: 8 });
  await user.click(line(/may not have got this/).getByRole("button", { name: "Resend: Release" }));
  expect(agentsSent("group_ask_again")).toHaveLength(2);
  await user.click(line(/^Customer mails is at its usage limit/).getByRole("button", { name: "Cancel: Customer mails" }));
  expect([...agentsSent("group_cancel_ask")]).toMatchObject([{ topic: "group-full", no: 4 }]);
  await waitFor(() => expect(asks()).toContain("You took back what Customer mails was asked"));
});

test("a member's question is answered where it was asked", async () => {
  const { user } = await openGroup("question");
  const card = await waitFor(() => within(document.querySelector<HTMLElement>(".ask-line__card")!));
  expect(asks()).toEqual(["HUD has a question for you"]);
  expect(all(".chat__bottom > [role=status]").map((el) => el.textContent)).toEqual(["HUD has a question for you"]);
  await user.click(card.getAllByRole("button")[0]);
  await waitFor(() => expect([...sentFrames(["press"])]).toMatchObject([{ topic: "t2" }]));
});

test("@ offers the group's agents first, and a message that asks nobody says so once no menu is open", async () => {
  const { user } = await openGroup("plain");
  await waitFor(() => expect(writers()).toHaveLength(2));
  await user.type(field(), "@");
  await waitFor(() => expect(all(".mention__name").slice(0, 2).map((el) => el.textContent)).toEqual(["Copy", "Photos"]));
  expect(note()).toBe("");
  await user.keyboard("{Enter}");
  await user.type(field(), "go on");
  expect(field()).toHaveTextContent("@Copy go on");
  expect(note()).toBe("");
  await user.clear(field());
  await user.type(field(), "thanks");
  await waitFor(() => expect(note()).toMatch(/^This asks nobody/));
  await user.keyboard("{Enter}");
  await waitFor(() => expect([...sentFrames(["send"])]).toMatchObject([{ topic: "group-plain", text: "thanks" }]));
});

test("@ leaves out the chats and tasks that would read as one of the group's agents", async () => {
  const { user } = await openGroup("plain");
  for (const member of ['{"no":1,"name":"Release"}', '{"no":2,"name":"Renew"}']) await mock(`/groups?topic=group-plain&member=${encodeURIComponent(member)}`);
  await user.type(field(), "@Re");
  const names = () => all(".mention__name").map((el) => el.textContent);
  await waitFor(() => expect(names().slice(0, 2)).toEqual(["Release", "Renew"]));
  expect(names().filter((name) => /^(Release|Renew)/.test(name!))).toEqual(["Release", "Renew"]);
});

test("a question in a group needs the owner once: in its agent's own chat, or in the group while that has none here", async () => {
  const { store } = await openGroup("question");
  await waitFor(() => expect(store.state.topics.t2?.state).toBe("question"));
  const { stepWaiting } = await import("./shortcuts");
  const { sectionsNow } = await import("../model/sections");
  const needs = () => sectionsNow("state", store.view).sections.sections.find((section) => section.kind === "needs_you")?.rows.map((row) => row.topic);
  const open = () => (store.route.kind === "topic" ? store.route.topic : undefined);
  const walk = async () => {
    const stops: (string | undefined)[] = [];
    do {
      const from = open();
      stepWaiting(true);
      await waitFor(() => expect(open()).not.toBe(from));
      stops.push(open());
    } while (stops.indexOf(stops.at(-1)) === stops.length - 1);
    return stops;
  };
  expect(needs()).not.toContain("group-question");
  const stops = await walk();
  expect(stops).toEqual(expect.arrayContaining(["t2", "t3"]));
  expect(stops).not.toContain("group-question");
  // Its agent's chat is on another computer, which this app does not list.
  await mock(`/groups?topic=group-question&member=${encodeURIComponent('{"no":1,"topic":null}')}`);
  await waitFor(() => expect(needs()?.filter((topic) => topic === "group-question")).toHaveLength(1));
  expect(await walk()).toContain("group-question");
});

test("while its keeper is away what is written waits here, and goes by itself after", async () => {
  const { user } = await openGroup("away", "group-plain");
  await waitFor(() => expect(note()).not.toBe(""));
  expect(note()).not.toMatch(/asks nobody/);
  await user.type(field(), "hello");
  await waitFor(() => expect(note()).toMatch(/can't be reached.*This asks nobody/));
  await user.clear(field());
  await user.type(field(), "@Copy are you there?");
  expect(note()).not.toMatch(/asks nobody/);
  await user.keyboard("{Enter}");
  await waitFor(() => expect(field()).toHaveTextContent(/^$/));
  expect(main().getByText(/are you there\?/)).toBeInTheDocument();
  await mock(`/groups?topic=group-plain&change=${encodeURIComponent('{"away":false}')}`);
  await waitFor(() => expect(writers().at(-1)).toBe("Copy"), { timeout: 10_000 });
  expect(main().getByText(/^Done: Copy are you there/)).toBeInTheDocument();
});

test("who else reads what it asks stands over the box while its agents' project is shared", async () => {
  await openGroup("plain");
  await waitFor(() => expect(writers()).toHaveLength(2));
  expect(note()).toBe("");
  const change = (readBy: string[]) => mock(`/groups?topic=group-plain&change=${encodeURIComponent(JSON.stringify({ read_by: readBy }))}`);
  await change(["Ana"]);
  await waitFor(() => expect(note()).toBe("Ana can read these agents' own chats, and what is asked of them here."));
  await change([]);
  await waitFor(() => expect(note()).toBe(""));
});

test("its agents: stop one or all, rename, take out, add", async () => {
  const { user } = await openGroup("plain");
  const sheet = await agents(user, "Checkout launch");
  await mock(`/groups?topic=group-plain&by=1&text=${encodeURIComponent("@Photos one more")}`);
  await user.click(await sheet.findByRole("button", { name: "Stop Photos" }));
  expect([...agentsSent("interrupt")]).toMatchObject([{ topic: "group-plain", no: 2 }]);
  await waitFor(() => expect(notices()).toContain("You stopped Photos"));

  await user.click(sheet.getByRole("button", { name: "More for Photos" }));
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  const rename = await dialog("Rename Photos");
  await user.clear(rename.getByRole("textbox"));
  await user.type(rename.getByRole("textbox"), "Pictures");
  await user.click(rename.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(notices()).toContain("Photos is now Pictures"));

  await user.click(sheet.getByRole("button", { name: "More for Pictures" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove from group" }));
  await user.click((await dialog("Remove Pictures?")).getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(notices()).toContain("Pictures left"));

  await user.click(sheet.getByRole("button", { name: "Add agent" }));
  const add = await dialog("Add agent");
  expect(add.getByText("Each agent keeps its own chat and answers from all it knows.")).toBeInTheDocument();
  const refused = all(".group-picker button:disabled");
  expect(refused.length).toBeGreaterThan(0);
  for (const it of refused) expect(it.querySelector(".item__sub")).not.toBeEmptyDOMElement();
  await user.click(all(".group-picker button:not(:disabled)")[0]);
  await waitFor(() => expect(agentsSent("group_add")).toHaveLength(1));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add agent" })).toBeNull());
});

/** New chat, turned to a group. */
async function newGroup(user: Opened["user"]) {
  await newAgent(user);
  await user.click(document.querySelector(".new-chat__type")!);
  await user.click(await screen.findByRole("menuitemradio", { name: /^Group/ }));
  return dialog("New group");
}

test("New chat makes a group of the agents picked, by the names typed", async () => {
  const { user } = await openApp("#/", { before: async () => void (await mock("/groups")) });
  const making = await newGroup(user);
  const create = making.getByRole("button", { name: "Create the group" });
  expect(create).toBeDisabled();
  for (const at of [0, 1]) await user.click(all(".group-picker button:not(:disabled)")[at]);
  const [first] = making.getAllByRole("textbox", { name: /^What the group calls / });
  await user.clear(first);
  await user.type(first, "Ada");
  await user.type(making.getByRole("textbox", { name: "Name" }), "Launch");
  await user.click(create);
  await waitFor(() => expect(agentsSent("group_create")).toHaveLength(1));
  const { group, title, agents } = agentsSent("group_create")[0] as { group: string; title: string; agents: { name: string }[] };
  expect([group, title, agents.length, agents[0].name]).toEqual([expect.stringMatching(/^[0-9a-f]{16}$/), "Launch", 2, "Ada"]);
  await screen.findByRole("main", { name: "Launch" });
  await waitFor(() => expect(notices()[0]).toBe("Ada joined"));
  expect(strip()).toBeNull();
});

test("Enter in Find an agent makes no group, and one asked for again is the same only with the same choices", async () => {
  const { user } = await openApp("#/", { before: async () => void (await mock("/groups"), await mock("/fail?request=agents.group_create&message=No answer")) });
  const making = await newGroup(user);
  await user.click(all(".group-picker button:not(:disabled)")[0]);
  await user.type(making.getByRole("textbox", { name: "Find an agent" }), "e{Enter}");
  expect(agentsSent("group_create")).toHaveLength(0);
  const name = making.getByRole("textbox", { name: "Name" });
  const press = async (title: string, times: number) => {
    await user.clear(name);
    await user.type(name, title);
    await user.click(making.getByRole("button", { name: "Create the group" }));
    await waitFor(() => expect(agentsSent("group_create")).toHaveLength(times));
    await making.findByRole("alert");
    return (agentsSent("group_create")[times - 1] as { group: string }).group;
  };
  const first = await press("One", 1);
  expect(await press("One", 2)).toBe(first);
  expect(await press("Two", 3)).not.toBe(first);
  expect(await press("One", 4)).toBe(first);
  // An agent's title that changes by itself is no other choice; a name typed for it is.
  const { agents } = agentsSent("group_create")[3] as { agents: { topic: string; name: string }[] };
  const called = making.getByRole("textbox", { name: /^What the group calls/ });
  await mock(`/retitle?topic=${agents[0].topic}&title=Elsewhere`);
  await waitFor(() => expect(called).toHaveValue("Elsewhere"));
  expect(await press("One", 5)).toBe(first);
  expect(agentsSent("group_create")[4]).toMatchObject({ agents: [{ name: "Elsewhere" }] });
  await user.type(called, " too");
  expect(await press("One", 6)).not.toBe(first);
});

test("a group whose answer was lost is the same one again after its form was closed", async () => {
  const { user } = await openApp("#/", { before: async () => void (await mock("/groups"), await mock("/fail?request=agents.group_create&message=No answer")) });
  const ids = [];
  for (const times of [1, 2]) {
    const making = await newGroup(user);
    await user.click(all(".group-picker button:not(:disabled)")[0]);
    await user.click(making.getByRole("button", { name: "Create the group" }));
    await waitFor(() => expect(agentsSent("group_create")).toHaveLength(times));
    await making.findByRole("alert");
    ids.push((agentsSent("group_create")[times - 1] as { group: string }).group);
    await user.click(making.getByRole("button", { name: "Cancel" }));
  }
  expect(ids[1]).toBe(ids[0]);
});

test("a deleted group's id makes none again", async () => {
  const { store } = await openGroup("people");
  store.groupIds.set("Launch", "00000000000000a1");
  await store.call("agents", "delete", { topic: "group-people" }, 10);
  await waitFor(() => expect(store.state.topics["group-people"]).toBeUndefined());
  expect(store.groupIds.size).toBe(0);
});

/** The names over the cards of what people wrote. */
const cards = () => all(".chat__scroll .bubble--origin").map((el) => el.getAttribute("aria-label"));
const marks = () => all(".chat__scroll .row-mark").map((el) => el.textContent);

test("what a person wrote is a card of theirs by the group's name, and their held ask is let go", async () => {
  const { user } = await openGroup("people");
  await waitFor(() => expect(cards()).toEqual(["From Ana", "From Ana", "From Bo"]));
  expect(writers()).toEqual(["Planner"]);
  await user.click(await screen.findByRole("button", { name: "Let it answer: Planner" }));
  await waitFor(() => expect(writers()).toEqual(["Planner", "Planner"]));
});

test("the owner adds a person with what they read chosen, renames and removes them", async () => {
  const { user } = await openGroup("people");
  const sheet = await agents(user, "Garden plan");
  await user.click(sheet.getByRole("button", { name: "Add person" }));
  const add = await dialog("Add person");
  const [chris, ana] = await add.findAllByRole("button", { name: /^(Chris|Ana)/ });
  expect(ana).toBeDisabled();
  expect(ana).toHaveTextContent("In the group already");
  expect(add.getByRole("button", { name: "Add" })).toBeDisabled();
  await user.click(chris);
  expect(add.getByText(/can read what is said here from now on and ask these agents/)).toBeInTheDocument();
  await user.click(add.getByRole("radio", { name: "All that was said" }));
  expect(add.getByText(/can read all that was said here/)).toBeInTheDocument();
  await user.click(add.getByRole("button", { name: "Add" }));
  await waitFor(() => expect([...agentsSent("group_add_person")]).toMatchObject([{ topic: "group-people", person: "chris", all: true }]));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add person" })).toBeNull());

  await user.click(sheet.getByRole("button", { name: "More for Bo" }));
  await user.click(await screen.findByRole("menuitem", { name: "Rename…" }));
  const rename = await dialog("Rename Bo");
  await user.clear(rename.getByRole("textbox"));
  await user.type(rename.getByRole("textbox"), "Robin");
  await user.click(rename.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(notices()).toContain("Bo is now Robin"));
  await waitFor(() => expect(cards()).toContain("From Robin"));

  await user.click(sheet.getByRole("button", { name: "More for Robin" }));
  await user.click(await screen.findByRole("menuitem", { name: "Remove from group" }));
  const remove = await dialog("Remove Robin?");
  expect(remove.getByText(/can no longer read this group/)).toBeInTheDocument();
  await user.click(remove.getByRole("button", { name: "Remove" }));
  await waitFor(() => expect(sheet.queryByText("Robin")).toBeNull());
  expect(cards()).toContain("From Robin");
});

test("a person reads and writes in another's group and leaves it, and changes nothing else", async () => {
  const { user } = await openGroup("guest");
  await waitFor(() => expect(cards()).toEqual(["From the owner", "From Bo"]));
  expect(writers()).toEqual(["Planner"]);
  expect(marks()).toEqual(["A file (48 KB) only the owner can open.", "A linked file stays with the owner."]);
  expect(document.querySelector(".chat__scroll")).toHaveTextContent("An earlier message");
  expect(asks()).toContain("Planner answers once the owner lets it");
  expect(screen.queryByRole("button", { name: /^Let it answer/ })).toBeNull();

  await user.type(field(), "@");
  await waitFor(() => expect(all(".mention__name").map((el) => el.textContent)).toEqual(["Planner", "Photos"]));
  await user.keyboard("{Enter}");
  await user.type(field(), "is it done?{Enter}");
  await waitFor(() => expect([...sentFrames(["send"])]).toMatchObject([{ topic: "group-guest", text: "@Planner is it done?" }]));
  await waitFor(() => expect(main().getByText(/^Done: Planner is it done/)).toBeInTheDocument());

  const sheet = await agents(user, "Garden plan");
  expect(all(".group-sheet .item__title").map((el) => el.textContent)).toEqual(["Planner", "Photos", "The owner", "Ana", "Bo"]);
  expect(sheet.queryByRole("button", { name: /^(More for|Add)/ })).toBeNull();
  expect(sheet.queryByText("Its chat is gone")).toBeNull();
  await user.click(sheet.getByRole("button", { name: "Leave group" }));
  const leave = await dialog("Leave Garden plan?");
  await user.click(leave.getByRole("button", { name: "Leave" }));
  await waitFor(() => expect([...agentsSent("group_leave")]).toMatchObject([{ topic: "group-guest" }]));
  await waitFor(() => expect(screen.queryByRole("main", { name: "Garden plan" })).toBeNull());
});

test("/read in a group goes as it is typed", async () => {
  const { user } = await openGroup("plain");
  await user.type(field(), "/read{Enter}");
  await waitFor(() => expect([...sentFrames(["send"])]).toMatchObject([{ topic: "group-plain", text: "/read" }]));
  expect(document.querySelector("dialog[open]")).toBeNull();
});

test("a member's question in a group has no numbers, and no digit answers it", async () => {
  const { user, store } = await openGroup("question");
  const card = await waitFor(() => document.querySelector<HTMLElement>(".ask-line__card")!);
  await waitFor(() => expect(within(card).getAllByRole("button").length).toBeGreaterThan(0));
  expect(card.querySelector("kbd")).toBeNull();
  (document.activeElement as HTMLElement | null)?.blur();
  await user.keyboard("1");
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect([...sentFrames(["press"])]).toEqual([]);
  expect(store.state.topics.t2?.state).toBe("question");
});

test("turning New chat to a group ends a voice note being recorded, unsent", async () => {
  const { user } = await openApp("#/", { before: async () => void (await mock("/groups")) });
  // The app's own copy, loaded as it opened.
  const { Recorder } = await import("../model/recorder");
  vi.spyOn(Recorder.prototype, "start").mockImplementation(async function (this: Mic) {
    this.active = true;
    return true;
  });
  const finish = vi.spyOn(Recorder.prototype, "finish").mockImplementation(async function (this: Mic) {
    this.active = false;
    return undefined;
  });
  await newAgent(user);
  const mic = screen.getByRole("button", { name: "Record a voice message" });
  await waitFor(() => expect(mic).not.toHaveAttribute("aria-disabled"));
  mic.focus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(document.querySelector(".new-chat .recording")).not.toBeNull());
  await user.click(document.querySelector(".new-chat__type")!);
  await user.click(await screen.findByRole("menuitemradio", { name: /^Group/ }));
  await dialog("New group");
  expect([...finish.mock.calls]).toEqual([[true]]);
});

test("switched off, nothing of it shows", async () => {
  const { user } = await openApp("#/");
  await newAgent(user);
  await user.click(document.querySelector(".new-chat__type")!);
  await screen.findByRole("menuitemradio", { name: /^Manager/ });
  expect(screen.queryByRole("menuitemradio", { name: /^Group/ })).toBeNull();
});
