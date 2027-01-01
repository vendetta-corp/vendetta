// What the new agent form shows is what it sends, and what cannot start it does not offer: in the message box's
// form and in the manager's dialog. The decisions' cases are fixtures/kit/new_agent.json.
import { render } from "@testing-library/react";
import { expect, onTestFinished, test, vi } from "vitest";
import type { ProjectSession } from "../kit/support";
import type * as Wire from "../kit/wire";
import type { Recorder as Mic } from "../model/recorder";
import { type Opened, all, launched, mock, newAgent, newChatScreen, openApp, poll, screen, startSelecting, waitFor, within } from "../test/app";

const host = (place: string, more: Partial<Wire.ProjectPlace> = {}): Wire.ProjectPlace => ({ place, kind: "host", os: "linux", tags: [], checkout: "/home/me/shop", clonable: false, ...more });
const box = (place: string, on: string, more: Partial<Wire.ProjectPlace> = {}): Wire.ProjectPlace => ({ place, kind: "sandbox", on, os: "linux", tags: [], checkout: "/src/shop", clonable: false, ...more });
const record = (name: string, defaultPlace: string, ...places: Wire.ProjectPlace[]): ProjectSession => ({ name, cwd: `/home/me/${name}`, id: name, defaultPlace, places });
const CHATS = { ...record("Chats", "host", host("host")), cwd: "", id: "chats", chats: true as const };

/** The app listing just these projects, which `list` changes as the server would. */
async function world(...projects: ProjectSession[]) {
  return listing(await openApp(), projects);
}
async function listing(app: Opened, projects: ProjectSession[]) {
  const { store } = app;
  await store.refreshLaunchOptions();
  vi.spyOn(store, "refreshProjects").mockImplementation(async () => {});
  vi.spyOn(store, "refreshLaunchOptions").mockImplementation(async () => {});
  // The mock knows none of them: what is sent is read here.
  const create = vi.spyOn(store, "createAgent").mockResolvedValue({ kind: "failed", message: "Not now" });
  const list = (...now: ProjectSession[]) => {
    store.projects = [CHATS, ...now];
    store.changed();
  };
  list(...projects);
  return { ...app, create, list, sent: () => create.mock.calls.at(-1)![0] };
}
const form = () => newChatScreen();
const button = (name: RegExp | string) => form().getByRole("button", { name });

async function pickProject(user: Opened["user"], name: string) {
  await user.click(button(/^Project: /));
  await user.click(await form().findByRole("option", { name: new RegExp(`^${name}`) }));
}
async function pickHost(user: Opened["user"], project: string, name: RegExp) {
  await user.click(button(/^Host: /));
  await user.click(within(await screen.findByRole("dialog", { name: `Start ${project} on` })).getByRole("option", { name }));
}
async function harnesses(user: Opened["user"]) {
  await user.click(button(/^Harness: /));
  const names = (await screen.findAllByRole("menuitemradio")).map((item) => item.textContent);
  await user.keyboard("{Escape}");
  return names;
}

test("the place shown decides host or sandbox, both ways round", async () => {
  const { user, sent } = await world(record("shop", "vm/shop", host("vm"), box("vm/shop", "vm")), record("till", "vm", host("vm"), box("vm/till", "vm")));
  await newAgent(user);
  await user.type(form().getByRole("textbox", { name: "First message" }), "Hello");
  // A sandbox by default: only what runs there, and no login.
  await pickProject(user, "shop");
  expect(button("Host: vm, sandbox shop")).toBeInTheDocument();
  expect(await harnesses(user)).not.toContain("Codex");
  expect(form().queryByRole("button", { name: /^Login: / })).toBeNull();
  // Its host picked: a host's words, harnesses and login.
  await pickHost(user, "shop", /^vm/);
  expect(button("Host: vm")).toHaveTextContent(/^vm$/);
  expect(await harnesses(user)).toContain("Codex");
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(sent()).toMatchObject({ project_id: "shop", place: "vm", login: { provider: "claude", source: "own" } }));
  // The other way round.
  await pickProject(user, "till");
  expect(button("Host: vm")).toBeInTheDocument();
  await pickHost(user, "till", /^till/);
  expect(await harnesses(user)).not.toContain("Codex");
  await user.click(button("Start the agent in till"));
  await waitFor(() => expect(sent()).toMatchObject({ project_id: "till", place: "vm/till", provider: "claude" }));
  expect(sent()).not.toHaveProperty("login");
});

test("a place picked that goes away stays, unreachable, and Start waits for another", async () => {
  const [desk, vm, inside] = [host("desk"), host("vm"), box("vm/shop", "vm", { checkout: undefined, clonable: true })];
  const { user, list, sent, create } = await world(record("shop", "desk", desk, vm, inside));
  await newAgent(user);
  await pickProject(user, "shop");
  await user.type(form().getByRole("textbox", { name: "First message" }), "Hello");
  await pickHost(user, "shop", /^New sandbox/);
  list(record("shop", "desk", desk, { ...vm, refused: "worker_unreachable" }));
  await waitFor(() => expect(form().getByRole("alert")).toHaveTextContent("vm is unreachable"));
  // As it read before.
  expect(button("Host: vm, new sandbox")).toBeInTheDocument();
  expect(button("Start the agent in shop")).toBeDisabled();
  await user.keyboard("{Enter}");
  expect(create).not.toHaveBeenCalled();
  await user.click(button(/^Host: /));
  const picker = within(await screen.findByRole("dialog", { name: "Start shop on" }));
  expect(picker.getByRole("option", { selected: true })).toHaveTextContent("Not reachable now");
  await user.keyboard("{Escape}");
  // Its host answers again without it: the sandbox itself is gone.
  list(record("shop", "desk", desk, vm));
  await waitFor(() => expect(form().getByRole("alert")).toHaveTextContent("New sandbox for shop is no longer listed"));
  await user.click(button(/^Host: /));
  const now = within(await screen.findByRole("dialog", { name: "Start shop on" }));
  expect(now.getByRole("option", { selected: true })).toHaveTextContent("No longer listed");
  await user.click(now.getByRole("option", { name: /^desk/ }));
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(sent()).toMatchObject({ place: "desk" }));
});

test("a shared project whose sharer unlinks stays picked, and nothing starts", async () => {
  const { user, store } = await world();
  const groups = store.state.groups;
  const soup = (sharedState: "linked" | "unreachable") => {
    store.state.groups = { ...groups, soup: { id: "soup", name: "soup", sharedBy: "Ana", sharedState } as (typeof groups)[string] };
    store.changed();
  };
  soup("linked");
  await newAgent(user);
  await pickProject(user, "soup");
  expect(form().getByRole("group", { name: "Host: Ana's sandbox" })).toBeInTheDocument();
  await user.type(form().getByRole("textbox", { name: "First message" }), "Hello");
  soup("unreachable");
  await waitFor(() => expect(form().getByRole("alert")).toHaveTextContent("Ana's Vendetta is unreachable"));
  expect(button("Project: soup")).toBeInTheDocument();
  expect(button("Start the agent in soup")).toBeDisabled();
  // Ana shares it no more: nothing to wait for.
  store.state.groups = groups;
  store.changed();
  await waitFor(() => expect(form().getByRole("alert")).toHaveTextContent("soup is no longer shared with you"));
});

test("a form opened on a shared project stays on it while its sharer is away", async () => {
  const { store } = await world();
  const groups = store.state.groups;
  const soup = (sharedState: "linked" | "unreachable") => {
    store.state.groups = { ...groups, soup: { id: "soup", name: "soup", sharedBy: "Ana", sharedState } as (typeof groups)[string] };
    store.changed();
  };
  soup("linked");
  const { NewChat } = await import("./NewChat");
  render(<NewChat project="soup · Ana" onClose={() => {}} />);
  await waitFor(() => expect(button("Project: soup")).toBeInTheDocument());
  soup("unreachable");
  await waitFor(() => expect(form().getByRole("alert")).toHaveTextContent("Ana's Vendetta is unreachable"));
  expect(button("Project: soup")).toBeInTheDocument();
  soup("linked");
  await waitFor(() => expect(form().queryByRole("alert")).toBeNull());
});

test("a model and effort stay with the harness they were picked for when the place changes it", async () => {
  const { user, sent } = await world(record("shop", "vm", host("vm"), box("vm/shop", "vm")));
  await newAgent(user);
  await pickProject(user, "shop");
  await user.click(button(/^Harness: /));
  await user.click(await screen.findByRole("menuitemradio", { name: "Codex" }));
  await user.click(button(/^Model: /));
  await user.click(await screen.findByRole("menuitemradio", { name: "Other…" }));
  await user.type(form().getByRole("textbox", { name: "Model name" }), "gpt-special");
  await pickHost(user, "shop", /^shop/);
  expect(button("Harness: Claude")).toBeInTheDocument();
  // Its sandbox says nothing: what Claude starts with on the computers, by name.
  expect(button("Model: Opus 5.5")).toBeInTheDocument();
  await user.type(form().getByRole("textbox", { name: "First message" }), "Hello");
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(sent()).toMatchObject({ provider: "claude", place: "vm/shop", model: "claude-opus-5-5", effort: "medium" }));
});

test("each model's own efforts are offered, and what its harness starts with is chosen from the start", async () => {
  const { user, store, sent } = await world(record("shop", "vm", host("vm")));
  const [neon, helium, conductor] = [
    { id: "neon", name: "Neon", efforts: ["low", "high"] },
    { id: "helium", name: "Helium", efforts: ["low", "medium"] },
    { id: "conductor", name: "Conductor", efforts: [] },
  ];
  const efforts = ["low", "medium", "high"];
  store.harnesses = [...store.harnesses.filter((h) => h.id !== "agy"), { id: "agy", name: "Antigravity", capabilities: ["launch"], efforts, launchable: true, running: true }];
  store.launchOptions = {
    ...store.launchOptions!,
    providers: [...store.launchOptions!.providers, { provider: "agy", models: [neon, helium, conductor], efforts, team: {} }],
    defaults: { vm: { agy: [{ model: "neon", efforts: { neon: "high", helium: "medium" } }] } },
  };
  store.changed();
  await newAgent(user);
  await pickProject(user, "shop");
  await user.type(form().getByRole("textbox", { name: "First message" }), "Hello");
  const pick = async (menu: RegExp, name: string) => {
    await user.click(button(menu));
    await user.click(await screen.findByRole("menuitemradio", { name }));
  };
  const offered = async (menu: RegExp) => {
    await user.click(button(menu));
    const names = (await screen.findAllByRole("menuitemradio")).map((item) => item.textContent);
    await user.keyboard("{Escape}");
    return names;
  };
  await pick(/^Harness: /, "Antigravity");
  expect(await offered(/^Model: Neon$/)).toEqual(["Neon", "Helium", "Conductor", "Other…"]);
  expect(await offered(/^Effort: high$/)).toEqual(["low", "high"]);
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(sent()).toMatchObject({ provider: "agy", place: "vm", model: "neon", effort: "high" }));
  // One it does not take goes with the model it was picked for.
  await pick(/^Effort: /, "high");
  await pick(/^Model: /, "Helium");
  expect(await offered(/^Effort: medium$/)).toEqual(["low", "medium"]);
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(sent()).toMatchObject({ model: "helium", effort: "medium" }));
  await pick(/^Model: /, "Conductor");
  expect(form().queryByRole("button", { name: /^Effort: / })).toBeNull();
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(sent()).toMatchObject({ model: "conductor" }));
  expect(sent()).not.toHaveProperty("effort");
});

test("until what the harnesses run with is read, the form says it is loading, and no value", async () => {
  const { user, store } = await world(record("shop", "vm", host("vm")));
  const options = store.launchOptions;
  store.launchOptions = undefined;
  store.changed();
  await newAgent(user);
  await pickProject(user, "shop");
  for (const choice of ["Model", "Effort"]) expect(form().getByRole("group", { name: `${choice}: loading` })).toHaveTextContent(/^…$/);
  store.launchOptions = options;
  store.changed();
  await waitFor(() => expect(button("Model: Opus 5.5")).toBeInTheDocument());
  expect(button("Effort: medium")).toBeInTheDocument();
});

test("a project the picked harness runs nowhere in is grey, and says why", async () => {
  const { user } = await world(record("shop", "vm/shop", box("vm/shop", "vm")), record("till", "vm/till", box("vm/till", "vm"), host("vm")));
  await newAgent(user);
  await user.click(button(/^Harness: /));
  await user.click(await screen.findByRole("menuitemradio", { name: "Codex" }));
  await user.click(button(/^Project: /));
  const shop = await form().findByRole("option", { name: /^shop/ });
  expect(shop).toBeDisabled();
  expect(shop).toHaveTextContent(/Its sandbox runs .*Claude.* only/);
  // Its host runs it.
  expect(form().getByRole("option", { name: /^till/ })).toBeEnabled();
});

test("the harness a sandbox shows is not the owner's pick until they tap it", async () => {
  const { user, store } = await world(record("shop", "vm/shop", host("vm"), box("vm/shop", "vm")), record("till", "mac", host("mac")));
  store.launchOptions = { ...store.launchOptions!, placement: { mac: { claude: { reason: "Claude stays off the Mac" } } } };
  store.changed();
  await newAgent(user);
  const harness = async (name: string) => {
    await user.click(button(/^Harness: /));
    await user.click(await screen.findByRole("menuitemradio", { name }));
  };
  await harness("Codex");
  await pickProject(user, "shop");
  expect(button("Harness: Claude")).toBeInTheDocument();
  // Picked, it would start the owner's Codex.
  await user.click(button(/^Project: /));
  expect(await form().findByRole("option", { name: /^till/ })).toBeEnabled();
  await user.click(form().getByRole("option", { name: /^till/ }));
  expect(button("Harness: Codex")).toBeInTheDocument();
  await pickProject(user, "shop");
  await harness("Claude");
  await pickHost(user, "shop", /^vm/);
  expect(button("Harness: Claude")).toBeInTheDocument();
  await user.click(button(/^Project: /));
  expect(await form().findByRole("option", { name: /^till/ })).toBeDisabled();
  expect(form().getByRole("option", { name: /^till/ })).toHaveTextContent("Claude can't start here: Claude stays off the Mac");
});

/** The dialog for the chats selected, turned to an agent. */
async function dialog(user: Opened["user"]) {
  await startSelecting(user);
  await user.click(await screen.findByRole("checkbox", { name: "Select Checkout copy" }));
  await user.click(within(screen.getByRole("toolbar", { name: "Selected agents" })).getByRole("button", { name: "New manager" }));
  return within(await screen.findByRole("dialog", { name: "New manager" }));
}

test("a tap on a project's row starts it on its own place, not the one chosen before", async () => {
  const { user, sent, create } = await world(record("shop", "vm", host("vm"), box("vm/shop", "vm")), record("till", "vm/till", box("vm/till", "vm")), record("mine", "vm", host("vm", { refused: "worker_unreachable" })));
  const chat = await dialog(user);
  // Its team gone, it may be an agent.
  await user.click(chat.getByRole("button", { name: /^Remove / }));
  await user.click(chat.getByRole("radio", { name: "Agent" }));
  const agent = within(await screen.findByRole("dialog", { name: "New agent" }));
  await user.click(agent.getByRole("option", { name: /^shop/ }));
  expect(agent.getByRole("button", { name: "Host: vm" })).toBeInTheDocument();
  expect(agent.getByRole("option", { name: /^mine/ })).toBeDisabled();
  expect(agent.getByRole("option", { name: /^mine/ })).toHaveTextContent("vm is unreachable");
  await user.click(agent.getByRole("option", { name: /^till/ }));
  await waitFor(() => expect(create).toHaveBeenCalledTimes(1));
  expect(sent()).toEqual({ project_id: "till", place: "vm/till", provider: "claude", model: "claude-opus-5-5", effort: "medium" });
});

test("the manager's dialog asks for the project, its host, what it runs on, the request, then the team; Ctrl+Enter waits as Start does", async () => {
  const { user, create, list } = await world(record("shop", "vm", host("vm", { refused: "worker_unreachable" }), host("desk")));
  const chat = await dialog(user);
  await user.click(await chat.findByRole("option", { name: /^shop/ }));
  const order = all(".field__label", document.querySelector<HTMLElement>("dialog[open]")!).map((label) => label.textContent!.split(":")[0]);
  // Escape closes the places alone.
  await user.click(chat.getByRole("button", { name: /^Host: / }));
  await screen.findByRole("dialog", { name: "Start shop on" });
  await user.keyboard("{Escape}");
  expect(screen.queryByRole("dialog", { name: "Start shop on" })).toBeNull();
  expect(order.filter((label) => ["Project", "Host", "Harness", "Model", "Request", "Team", "Team model"].includes(label))).toEqual(["Project", "Host", "Harness", "Model", "Request", "Team", "Team model"]);
  await user.type(chat.getByRole("textbox", { name: "Request" }), "Ship it");
  expect(chat.getByRole("button", { name: "Start the manager in shop" })).toBeDisabled();
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(create).not.toHaveBeenCalled();
  list(record("shop", "vm", host("vm"), host("desk")));
  await waitFor(() => expect(chat.getByRole("button", { name: "Start the manager in shop" })).toBeEnabled());
  await user.keyboard("{Control>}{Enter}{/Control}");
  await waitFor(() => expect(create).toHaveBeenCalledWith(expect.objectContaining({ project_id: "shop", place: "vm", manager: true, task: "Ship it" })));
});

test("a voice note whose start is refused stays in the form, and goes once another place takes it", async () => {
  const { user, create, list, sent } = await world(record("shop", "vm", host("vm"), host("desk")));
  const note = { kind: "voice" as const, mime: "audio/mp4", data: new Blob(["voice"]), fileName: "note.m4a", duration: 7 };
  // The app's own copy, loaded as it opened.
  const { Recorder } = await import("../model/recorder");
  vi.spyOn(Recorder.prototype, "start").mockImplementation(async function (this: Mic) {
    this.active = true;
    return true;
  });
  vi.spyOn(Recorder.prototype, "finish").mockImplementation(async function (this: Mic, cancel) {
    this.active = false;
    this.locked = false;
    return cancel ? undefined : note;
  });
  await newAgent(user);
  await pickProject(user, "shop");
  await user.click(button(/^Host: /));
  await user.click(within(await screen.findByRole("dialog", { name: "Start shop on" })).getByRole("option", { name: /^vm/ }));
  const mic = button("Record a voice message");
  mic.focus();
  await user.keyboard("{Enter}");
  // Its host goes while the owner speaks.
  list(record("shop", "vm", host("vm", { refused: "worker_unreachable" }), host("desk")));
  await waitFor(() => expect(form().getByRole("alert")).toHaveTextContent("vm is unreachable"));
  await user.keyboard("{Enter}");
  await waitFor(() => expect(form().getByLabelText("Voice note")).toHaveTextContent("Voice note, 0:07"));
  expect(create).not.toHaveBeenCalled();
  expect(button("Record a voice message")).toHaveAccessibleDescription("Send or remove the voice note first");
  // Its host back, nothing says it is away.
  list(record("shop", "vm", host("vm"), host("desk")));
  await waitFor(() => expect(button("Start the agent in shop")).toBeEnabled());
  expect(form().queryByRole("alert")).toBeNull();
  await pickHost(user, "shop", /^desk/);
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(sent()).toMatchObject({ place: "desk", voice: note }));
  // Refused by the server too: still here.
  await waitFor(() => expect(form().getByLabelText("Voice note")).toBeInTheDocument());
  await user.click(button("Remove the voice note"));
  expect(form().queryByLabelText("Voice note")).toBeNull();
  expect(button("Start the agent in shop")).toBeDisabled();
});

test("the places' foot names the default only where the project has one", async () => {
  const { user } = await openApp();
  await newAgent(user);
  await user.click(button(/^Project: /));
  await user.click(await form().findByRole("option", { name: /^acme-art/ }));
  await user.click(button(/^Host: /));
  expect(await screen.findByText("Change the default in the project's settings.")).toBeInTheDocument();
  await poll(launched, (l) => expect(l).toEqual([]));
});

test("a manager starts in one's own projects only, and a shared project says so", async () => {
  // Ana shares recipes with this person, who has a project of that name too.
  onTestFinished(async () => void (await mock("/sharing?off")));
  const { user } = await listing(await openApp("#/", { before: () => mock("/sharing?on") }), [record("recipes", "host", host("host"))]);
  await newAgent(user);
  await user.click(button(/^Project: /));
  const row = (name: RegExp) => form().getByRole("option", { name });
  await user.click(row(/^recipes.*Shared by Ana/));
  await user.type(form().getByRole("textbox", { name: "First message" }), "Look at the oven");
  expect(button("Start the agent in recipes")).toBeEnabled();
  await user.click(button("Type: Agent"));
  await user.click(await screen.findByRole("menuitemradio", { name: /^Manager/ }));
  expect(form().getByRole("alert")).toHaveTextContent("A manager starts in your own projects only");
  expect(button("Start the manager in recipes")).toBeDisabled();
  await user.click(button(/^Project: /));
  expect(row(/^recipes.*A manager starts in your own projects only/)).toBeDisabled();
});

test("Regular and Headless show for a supporting harness and computer, always send placement in the request, and reset on project or host change", async () => {
  const { user, store, create } = await world(
    record("shop", "vm", host("vm"), host("lab"), box("vm/shop", "vm")),
    record("other", "lab", host("lab")),
  );
  // Let startAgent build and send the real agents/create payload.
  create.mockRestore();
  const call = vi.spyOn(store, "call").mockResolvedValue({ kind: "failed", message: "Not now" });
  const payload = () => call.mock.calls.filter(([kind, action]) => kind === "agents" && action === "create").at(-1)?.[2] as Record<string, unknown>;
  await newAgent(user);
  await pickProject(user, "shop");
  const control = () => within(form().getByTestId("new-agent-headless"));
  expect(control().getByRole("radio", { name: "Regular" })).toBeChecked();
  expect(control().getByText("Runs in a terminal you can open.")).toBeInTheDocument();

  // Default Regular still sends placement: "tmux" in the outgoing create request.
  await user.type(form().getByRole("textbox", { name: "First message" }), "Go");
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(payload()).toMatchObject({ project_id: "shop", place: "vm", placement: "tmux" }));

  // Switch to Headless: note updates and outgoing create sends placement: "headless".
  await user.click(control().getByRole("radio", { name: "Headless" }));
  expect(control().getByText("Runs without a terminal. Lighter, and all in the apps.")).toBeInTheDocument();
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(payload()).toMatchObject({ project_id: "shop", place: "vm", placement: "headless" }));

  // Switching to another project resets the pick to that project's computer default (lab = Headless).
  await pickProject(user, "other");
  expect(control().getByRole("radio", { name: "Headless" })).toBeChecked();
  // Switching back to shop (vm = Regular) resets to Regular even after picking Regular on other.
  await user.click(control().getByRole("radio", { name: "Regular" }));
  await pickProject(user, "shop");
  expect(control().getByRole("radio", { name: "Regular" })).toBeChecked();

  // On lab (default Headless): switching host resets the pick to Headless; picking Regular sends "tmux".
  await pickHost(user, "shop", /^lab/);
  expect(control().getByRole("radio", { name: "Headless" })).toBeChecked();
  await user.click(control().getByRole("radio", { name: "Regular" }));
  await user.click(button("Start the agent in shop"));
  await waitFor(() => expect(payload()).toMatchObject({ project_id: "shop", place: "lab", placement: "tmux" }));

  // Hidden for Codex and sandbox; shown for managers too, sending placement alongside manager: true.
  await pickHost(user, "shop", /^vm/);
  expect(form().getByTestId("new-agent-headless")).toBeInTheDocument();
  await user.click(button(/^Harness: /));
  await user.click(await screen.findByRole("menuitemradio", { name: "Codex" }));
  expect(form().queryByTestId("new-agent-headless")).toBeNull();
  await user.click(button(/^Harness: /));
  await user.click(await screen.findByRole("menuitemradio", { name: "Claude" }));
  expect(form().getByTestId("new-agent-headless")).toBeInTheDocument();
  await pickHost(user, "shop", /^shop/);
  expect(form().queryByTestId("new-agent-headless")).toBeNull();
  await pickHost(user, "shop", /^vm/);
  expect(form().getByTestId("new-agent-headless")).toBeInTheDocument();
  await user.click(button("Type: Agent"));
  await user.click(await screen.findByRole("menuitemradio", { name: /^Manager/ }));
  expect(form().getByTestId("new-agent-headless")).toBeInTheDocument();
  await user.click(control().getByRole("radio", { name: "Headless" }));
  await user.click(button("Start the manager in shop"));
  await waitFor(() => expect(payload()).toMatchObject({ project_id: "shop", place: "vm", manager: true, placement: "headless" }));
  expect(payload()).not.toHaveProperty("team");
});
