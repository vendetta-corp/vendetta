// Projects across places, at phone width, as iOS shows them: a new agent offers its project's
// default place, with a sheet of every place and why one refuses; a project's settings set its
// name, colour, and default place; and a project in several checkouts lists each one's chats
// under its branch, each row naming its folder and branch (mock/projects.ts).
// How a narrow row cuts its folder is layout: e2e/places.spec.ts.
import { expect, test } from "vitest";
import { agentsSent, all, chatTitle, go, launched, mock, newAgent, newChatScreen, openAbout, openApp, poll, recordId, screen, waitFor, within } from "../test/app";

const PHONE = { width: 390, height: 844 };

/** A project's page; a phone shows the connection on home only, where `openApp` waits for it. */
async function project(name: string, before?: () => Promise<unknown>) {
  const app = await openApp("#/", { ...PHONE, before });
  go(`#/project/${name}`);
  await screen.findByRole("heading", { level: 1, name });
  return app;
}

const placeNote = () => document.querySelector(".new-chat__where");

/** The fleet's mac, not mac-mini beside it. */
const MAC = /^mac(?!-)/;

/** Picks a place of acme-art.shop by its name in the open sheet, once listed: the form shows the places it knew until it has read them again. */
async function pickPlace(user: Awaited<ReturnType<typeof openApp>>["user"], name: RegExp) {
  await user.click(await within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" })).findByRole("option", { name }));
}

test("a new agent starts on its project's default place, or another picked from its places", async () => {
  const { user } = await project("acme-art.shop");
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  // Its default, gpu-rig, has no checkout yet: it clones there first.
  await user.click(await chat.findByRole("button", { name: "Host: gpu-rig" }));
  expect(placeNote()).toHaveTextContent("Clones acme-art.shop there first");
  const sheet = within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" }));
  const places = sheet.getAllByRole("option");
  expect(places).toHaveLength(3);
  expect(places[0]).toHaveTextContent("gpu-rig");
  expect(places[0]).toHaveTextContent("Default");
  expect(places[0]).toHaveTextContent("Linux · gpu, big");
  expect(places[0]).toHaveAttribute("aria-selected", "true");
  expect(places[1]).toHaveTextContent("This computer");
  expect(places[1]).toHaveTextContent("In ~/projects/acme-art.shop");
  // mac-mini cannot reach its remote: it says why and cannot be picked.
  expect(places[2]).toHaveTextContent("forge.example does not answer from mac-mini");
  expect(places[2]).toBeDisabled();
  await user.click(places[1]);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Start acme-art.shop on" })).toBeNull());
  await chat.findByRole("button", { name: "Host: This computer" });
  // Its checkout is there: nothing to say.
  expect(placeNote()).toBeNull();
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Check the cart");
  await user.click(chat.getByRole("button", { name: "Start the agent in acme-art.shop" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("acme-art.shop"), place: "host", prompt: "Check the cart" })]));
});

test("a new agent starts on Auto, whose chat says which computer it got, until the project is set to one", async () => {
  const sets = agentsSent("project_set");
  const { user } = await project("vendetta", () => mock("/auto-places"));
  const start = async () => {
    await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
    return newChatScreen();
  };
  const chat = await start();
  await user.click(await chat.findByRole("button", { name: "Host: Auto" }));
  const places = within(await screen.findByRole("dialog", { name: "Start vendetta on" })).getAllByRole("option");
  expect(places[0]).toHaveTextContent("Auto");
  expect(places[0]).toHaveTextContent("Default");
  expect(places[0]).toHaveTextContent("Your computers in turn");
  expect(places[0]).toHaveAttribute("aria-selected", "true");
  expect(places[1]).toHaveTextContent("This computer");
  expect(places[1]).not.toHaveTextContent("Default");
  await user.click(places[0]);
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Check the cart");
  await user.click(chat.getByRole("button", { name: "Start the agent in vendetta" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("vendetta"), place: "auto" })]));
  expect((await launched())[0]).not.toHaveProperty("login");
  // Its chat opened, and names the computer picked.
  await waitFor(() => expect(location.hash).toMatch(/^#\/topic\//));
  await waitFor(() => expect(screen.getByRole("main")).toHaveTextContent("gpu-rig"));

  go("#/project/vendetta");
  await user.click(await screen.findByRole("button", { name: "Project actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Settings…" }));
  const dialog = within(await screen.findByRole("dialog", { name: "Project settings" }));
  await waitFor(() => expect(dialog.getByRole("option", { name: /Auto/ })).toHaveAttribute("aria-selected", "true"));
  await user.click(dialog.getByRole("option", { name: /This computer/ }));
  await user.click(dialog.getByRole("button", { name: "Save" }));
  await waitFor(() => expect([...sets]).toEqual([{ id: recordId("vendetta"), default_place: "host" }]));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Project settings" })).toBeNull());
  go("#/project/vendetta");
  await waitFor(() => expect(document.querySelector(".screen--project")).not.toBeNull());
  await (await start()).findByRole("button", { name: "Host: This computer" });
});

test("a project whose default place refuses says why and waits for another", async () => {
  const { user } = await project("kernel-notes");
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await chat.findByRole("button", { name: "Host: mac-mini" });
  expect(chat.getByRole("alert")).toHaveTextContent("Can't start here: forge.example does not answer from mac-mini");
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Read the notes");
  expect(chat.getByRole("button", { name: "Start the agent in kernel-notes" })).toBeDisabled();
  await user.click(chat.getByRole("button", { name: "Host: mac-mini" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start kernel-notes on" })).getByRole("option", { name: /This computer/ }));
  await user.click(chat.getByRole("button", { name: "Start the agent in kernel-notes" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("kernel-notes"), place: "host" })]));
});

test("a project's settings set its record's name, colour, and default place", async () => {
  const sets = agentsSent("project_set");
  const { user } = await project("peak-coach");
  await user.click(screen.getByRole("button", { name: "Project actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Settings…" }));
  // It reads the records first, in a dialog of the same name that it then replaces.
  await waitFor(() => expect(screen.getByRole("textbox", { name: "Project name" })).toHaveValue("peak-coach"));
  const dialog = within(screen.getByRole("dialog", { name: "Project settings" }));
  expect(dialog.getAllByRole("radio")).toHaveLength(12);
  const checked = all('[role="radio"][aria-checked="true"]', screen.getByRole("dialog", { name: "Project settings" }));
  expect(checked).toHaveLength(1);
  await waitFor(() => expect(dialog.getByRole("option", { name: /This computer/ })).toHaveAttribute("aria-selected", "true"));
  expect(dialog.getByRole("button", { name: "Save" })).toBeDisabled();
  const name = dialog.getByRole("textbox", { name: "Project name" });
  await user.clear(name);
  await user.type(name, "coach");
  // Another colour than the one it has.
  const other = checked[0].getAttribute("aria-label") === "Teal" ? "Rose" : "Teal";
  await user.click(dialog.getByRole("radio", { name: other }));
  await user.click(dialog.getByRole("option", { name: /gpu-rig/ }));
  await user.click(dialog.getByRole("button", { name: "Save" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Project settings" })).toBeNull());
  expect([...sets]).toEqual([{ id: recordId("peak-coach"), name: "coach", color: other === "Teal" ? 4 : 10, default_place: "gpu-rig" }]);
  // The group follows its record, and the page its name.
  await waitFor(() => expect(location.hash).toBe("#/project/coach"));
  await screen.findByRole("heading", { level: 1, name: "coach" });
  await user.click(screen.getByRole("button", { name: "Project actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Settings…" }));
  await waitFor(() => expect(within(screen.getByRole("dialog", { name: "Project settings" })).getByRole("option", { name: /gpu-rig/ })).toHaveTextContent("Default"));
});

test("a project in several checkouts lists all its chats beneath it, with no heading per checkout", async () => {
  // The first snapshot has them: Web client parity runs in the places worktree, the rest on main.
  await openApp("#/", { ...PHONE, before: () => mock("/checkouts") });
  const titles = (scope: HTMLElement) => all(".row__title", scope).map((el) => el.textContent);
  const home = () => screen.getByRole("region", { name: "vendetta" });
  await waitFor(() => expect(titles(home())).toEqual(expect.arrayContaining(["Web client parity", "Fix the HUD resize"])));
  expect(screen.queryByRole("heading", { name: "places" })).toBeNull();
  // Its page: one section of agents, those in the worktree among those on main.
  go("#/project/vendetta");
  const agents = await screen.findByRole("region", { name: "Agents" });
  expect(screen.queryByRole("region", { name: "places" })).toBeNull();
  expect(screen.queryByRole("region", { name: "main" })).toBeNull();
  await waitFor(() => expect(titles(agents)).toEqual(expect.arrayContaining(["Web client parity", "Fix the HUD resize"])));
});

test("a new manager for chosen chats offers its project's places, its refusing default holding Start", async () => {
  const { user } = await openApp("#/", PHONE);
  // After open, which resets the mock; the dialog reads the projects as it opens.
  await mock("/default-place?project=peak-coach&place=mac-mini");
  await user.click(document.querySelector<HTMLElement>(".list-head__menu")!);
  await user.click(await screen.findByRole("menuitem", { name: /^Select agents/ }));
  await user.click(await screen.findByRole("checkbox", { name: "Select Training coach" }));
  await user.click(screen.getByRole("button", { name: "New manager" }));
  const dialog = within(await screen.findByRole("dialog", { name: "New manager" }));
  // It starts where its team runs: peak-coach, whose default is mac-mini now.
  await waitFor(() => expect(dialog.getByRole("option", { name: /peak-coach/ })).toHaveAttribute("aria-selected", "true"));
  await dialog.findByRole("button", { name: "Host: mac-mini" });
  expect(dialog.getByRole("alert")).toHaveTextContent("Can't start here: forge.example does not answer from mac-mini");
  expect(dialog.getByRole("button", { name: "Start the manager in peak-coach" })).toBeDisabled();
  await user.click(dialog.getByRole("button", { name: "Host: mac-mini" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start peak-coach on" })).getByRole("option", { name: /This computer/ }));
  await dialog.findByRole("button", { name: "Host: This computer" });
  await user.click(dialog.getByRole("button", { name: "Start the manager in peak-coach" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("peak-coach"), place: "host", manager: true })]));
});

test("a project's actions on a phone are in one menu beside its pin", async () => {
  const { user } = await project("vendetta");
  const head = within(document.querySelector<HTMLElement>(".screen__head")!);
  expect(head.getByRole("button", { name: "Pin project" })).toBeInTheDocument();
  await user.click(head.getByRole("button", { name: "Project actions" }));
  expect(await screen.findByRole("menuitem", { name: "Settings…" })).toBeInTheDocument();
});

test("hosts first, then the project's sandbox: one with no checkout clones there first, one not linked says why quietly", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: "Host: gpu-rig" }));
  const sheetEl = await screen.findByRole("dialog", { name: "Start acme-art.shop on" });
  const sheet = within(sheetEl);
  await waitFor(() => expect(sheet.getAllByRole("option")).toHaveLength(6));
  const places = sheet.getAllByRole("option");
  expect(all(".place-list__group", sheetEl).map((el) => el.textContent)).toEqual(["Hosts", "Sandboxes"]);
  expect(places[3]).toHaveTextContent("mac");
  expect(places[3]).toHaveTextContent("macOS");
  expect(places[3]).toHaveTextContent("Clones it there first");
  expect(places[3]).toBeEnabled();
  expect(places[4]).toHaveTextContent("edge");
  expect(places[4]).toHaveTextContent("Not linked to the coordinator now");
  expect(places[4]).toBeDisabled();
  // Nothing to fix there: said quietly, in the same class as any place's status, not as an error.
  expect(places[4].querySelector(".place-row__status")?.className).toBe(places[3].querySelector(".place-row__status")?.className);
  // The sandbox comes last, as a new one, never as a host named like the project.
  expect(places[5]).toHaveTextContent("New sandbox for acme-art.shop");
  expect(places[5]).toHaveTextContent("On this computer · Linux");
  expect(places[5]).toHaveTextContent("Made first, with its own clone");
  await user.click(places[5]);
  await waitFor(() => expect(chat.getByRole("button", { name: "Host: This computer, new sandbox" })).toHaveTextContent(/^This computernew sandbox$/));
  expect(placeNote()).toHaveTextContent("Makes a sandbox for acme-art.shop first");
  await user.click(chat.getByRole("button", { name: "Host: This computer, new sandbox" }));
  await pickPlace(user, MAC);
  await chat.findByRole("button", { name: "Host: mac" });
  expect(placeNote()).toHaveTextContent("Clones acme-art.shop there first");
  // Claude may not run there, which is known once what it can start with was read.
  await chat.findByRole("button", { name: "Harness: Codex" });
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Build it on the Mac");
  await user.click(chat.getByRole("button", { name: "Start the agent in acme-art.shop" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("acme-art.shop"), place: "mac", prompt: "Build it on the Mac" })]));
});

test("Chats offers each place of the fleet that does not refuse, and starts there by its id", async () => {
  const { user } = await project("Chats", () => mock("/chats-places"));
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: "Host: This computer" }));
  const sheet = within(await screen.findByRole("dialog", { name: "Start Chats on" }));
  // mac-mini refuses: Chats does not offer it.
  await waitFor(() => expect(sheet.getAllByRole("option")).toHaveLength(2));
  const places = sheet.getAllByRole("option");
  expect(places[0]).toHaveTextContent("This computer");
  expect(places[1]).toHaveTextContent("vm");
  expect(places[1]).toHaveTextContent("In a folder of its own there");
  expect(places[1]).toBeEnabled();
  await user.click(places[1]);
  await chat.findByRole("button", { name: "Host: vm" });
  expect(placeNote()).toBeNull();
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Hello vm");
  await user.click(chat.getByRole("button", { name: "Start the agent in Chats" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: "chats", place: "vm", prompt: "Hello vm" })]));
});

test("Chats on this host names it too, so a new default elsewhere moves no start", async () => {
  const { user } = await project("Chats", () => mock("/chats-places"));
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await chat.findByRole("button", { name: "Host: This computer" });
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Hello here");
  await user.click(chat.getByRole("button", { name: "Start the agent in Chats" }));
  await poll(launched, (l) => expect(l).toHaveLength(1));
  const [launch] = await launched();
  expect(launch).toMatchObject({ project_id: "chats", place: "host", prompt: "Hello here" });
});

test("a place's rules gray a denied harness and login with the reason, and a place change re-grays and moves the pick", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  // gpu-rig allows everything: omp offers each login it runs on, its default picked; the models are that login's.
  await user.click(await chat.findByRole("button", { name: /^Harness: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "OMP" }));
  await user.click(await chat.findByRole("button", { name: "Login: Claude on gpu-rig" }));
  const logins = await screen.findAllByRole("menuitemradio");
  expect(logins.map((l) => l.textContent)).toEqual(["Claude on gpu-rig", "Claude on the coordinator", "Codex on gpu-rig", "Codex on the coordinator", "omp's own login"]);
  expect(logins.every((l) => !(l as HTMLButtonElement).disabled)).toBe(true);
  await user.click(screen.getByRole("menuitemradio", { name: "Codex on gpu-rig" }));
  await user.click(chat.getByRole("button", { name: /^Model: / }));
  expect((await screen.findAllByRole("menuitemradio")).map((r) => r.textContent)).toEqual(["openai-codex/gpt-5.5", "Other…"]);
  await user.keyboard("{Escape}");
  await user.click(chat.getByRole("button", { name: "Login: Codex on gpu-rig" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "Claude on gpu-rig" }));
  // The Mac denies omp Claude from this worker: the pick moves to its default there, the denied login grayed with why.
  await user.click(chat.getByRole("button", { name: "Host: gpu-rig" }));
  await pickPlace(user, MAC);
  await chat.findByRole("button", { name: "Host: mac" });
  // Under the place, one muted line each: the harnesses it refuses, then the chosen harness's logins.
  expect(all("p", chat.getByTestId("new-chat-placement")).map((p) => p.textContent)).toEqual([
    "Claude can't start here: Claude stays off the Mac",
    "Claude on mac can't be used here: The Mac uses the coordinator's Claude",
  ]);
  await user.click(await chat.findByRole("button", { name: "Login: Claude on the coordinator" }));
  const own = await screen.findByRole("menuitemradio", { name: /Claude on mac/ });
  expect(own).toBeDisabled();
  expect(own).toHaveTextContent("The Mac uses the coordinator's Claude");
  await user.keyboard("{Escape}");
  // Claude itself stays off the Mac: grayed with the reason, the server's default too, which is Claude.
  await user.click(chat.getByRole("button", { name: /^Harness: / }));
  const claude = await screen.findByRole("menuitemradio", { name: /^Claude/ });
  expect(claude).toBeDisabled();
  expect(claude).toHaveTextContent("Claude stays off the Mac");
  expect(screen.getByRole("menuitemradio", { name: /^Default/ })).toBeDisabled();
  await user.keyboard("{Escape}");
  // The place's default goes unnamed, as a start without a login takes it; another pick is sent.
  await user.click(chat.getByRole("button", { name: "Login: Claude on the coordinator" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "omp's own login" }));
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Build it on the Mac");
  await user.click(chat.getByRole("button", { name: "Start the agent in acme-art.shop" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ place: "mac", provider: "omp", login: { provider: "native", source: "own" } })]));
});

test("a place that denies the chosen harness moves it to one it allows", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  // The sheet is open before the Mac is listed.
  await mock("/delay?request=agents.projects&ms=500");
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await chat.findByRole("button", { name: "Harness: Claude" });
  await user.click(await chat.findByRole("button", { name: "Host: gpu-rig" }));
  await pickPlace(user, MAC);
  await chat.findByRole("button", { name: "Host: mac" });
  await waitFor(() => expect(chat.queryByRole("button", { name: "Harness: Claude" })).toBeNull());
  expect(chat.getByRole("button", { name: /^Login: / })).not.toHaveTextContent("Claude");
});

test("the host is always in words: a project with one place shows it with nothing to pick, and one login shows none", async () => {
  const { user } = await project("Chats");
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  expect(await chat.findByRole("group", { name: "Host: This computer" })).toHaveTextContent(/^This computer$/);
  expect(chat.queryByRole("button", { name: /^Host: / })).toBeNull();
  await user.click(await chat.findByRole("button", { name: /^Harness: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "OpenCode" }));
  await chat.findByRole("button", { name: "Harness: OpenCode" });
  expect(chat.queryByRole("button", { name: /^Login: / })).toBeNull();
});

test("a login the new place refuses gives way to the preselected one, and stays given up back on the old place", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: /^Harness: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "OMP" }));
  // The menu shows it by its harness and computer.
  expect(await chat.findByRole("button", { name: "Login: Claude on gpu-rig" })).toHaveTextContent(/^Claude on gpu-rig$/);
  await user.click(chat.getByRole("button", { name: "Login: Claude on gpu-rig" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "Codex on the coordinator" }));
  // Another harness starts on its own default login.
  await user.click(chat.getByRole("button", { name: /^Harness: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "Codex" }));
  await chat.findByRole("button", { name: "Login: Codex on gpu-rig" });
  await user.click(chat.getByRole("button", { name: /^Harness: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "OMP" }));
  await chat.findByRole("button", { name: "Login: Claude on gpu-rig" });
  // On gpu-rig everything is allowed: no lines. The Mac refuses that pick; back on gpu-rig, the preselected one stays.
  expect(chat.queryByTestId("new-chat-placement")).not.toBeInTheDocument();
  await user.click(chat.getByRole("button", { name: "Host: gpu-rig" }));
  await pickPlace(user, MAC);
  await chat.findByRole("button", { name: "Login: Claude on the coordinator" });
  await user.click(chat.getByRole("button", { name: "Host: mac" }));
  await pickPlace(user, /^gpu-rig/);
  await chat.findByRole("button", { name: "Login: Claude on gpu-rig" });
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Check the cart");
  await user.click(chat.getByRole("button", { name: "Start the agent in acme-art.shop" }));
  // Always named, the preselected one too.
  await poll(launched, (l) => expect(l).toEqual([{ project_id: recordId("acme-art.shop"), place: "gpu-rig", provider: "omp", model: "anthropic/claude-opus-5-5", effort: "medium", login: { provider: "claude", source: "own" }, prompt: "Check the cart" }]));
});

test("a start the place refuses says the server's message, only its code removed", async () => {
  await project("acme-art.shop");
  await mock("/fleet-places");
  const { store } = await import("../model/store");
  const outcome = await store.createAgent({ project_id: recordId("acme-art.shop"), place: "mac", provider: "claude", prompt: "Hi" });
  expect(outcome).toMatchObject({ kind: "failed", message: "claude may not run on mac: Claude stays off the Mac" });
  await waitFor(() => expect(document.querySelector(".toast")).toHaveTextContent(/^claude may not run on mac: Claude stays off the Mac$/));
  expect(document.querySelector(".toast")).not.toHaveTextContent("harness_denied");
});

test("a denied login is named the server's way, and only refusal codes are removed", async () => {
  await project("acme-art.shop");
  await mock("/fleet-places");
  const { store } = await import("../model/store");
  const { agentToast } = await import("../kit/agentToasts");
  const withoutRefusalCode = (message: string) => agentToast("create", "failed", message)?.text;
  const outcome = await store.createAgent({ project_id: recordId("acme-art.shop"), place: "mac", provider: "omp", login: { provider: "claude", source: "own" }, prompt: "Hi" });
  expect(outcome).toMatchObject({ kind: "failed", message: "omp's own Claude login may not be used on mac: The Mac uses the coordinator's Claude" });
  expect(withoutRefusalCode("login_sandbox: a sandbox's agents take the logins its Sharing grants")).toBe("a sandbox's agents take the logins its Sharing grants");
  // Another error keeps its subject.
  expect(withoutRefusalCode("codex: no such model")).toBe("codex: no such model");
});

test("Chats whose default is another worker starts there", async () => {
  const { user } = await project("Chats", async () => {
    await mock("/chats-places");
    await mock("/default-place?project=Chats&place=vm");
  });
  await user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await chat.findByRole("button", { name: "Host: vm" });
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Hello vm");
  await user.click(chat.getByRole("button", { name: "Start the agent in Chats" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: "chats", place: "vm", prompt: "Hello vm" })]));
});

test("every project's row says the host it starts on", async () => {
  const { user, store } = await openApp("#/", { ...PHONE, before: async () => { await mock("/sharing?on"); await mock("/fleet?paired"); } });
  await newAgent(user);
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: /^Project: / }));
  const row = (name: RegExp) => chat.getByRole("option", { name });
  await waitFor(() => expect(row(/^homelab/)).toHaveTextContent("desk · ~/infra/homelab"));
  expect(row(/^Chats/)).toHaveTextContent("desk · A new folder for each chat");
  expect(row(/^groceries/)).toHaveTextContent("desk · sandbox groceries · ~/projects/groceries");
  expect(row(/^qa-hello/)).toHaveTextContent("Shared by Ana, in their sandbox");
  // A project whose record lists no place starts on the app's own.
  store.projects = store.projects!.map((p) => (p.name === "homelab" ? { ...p, id: undefined, places: undefined } : p));
  // Until its worker says its name, its list has only its id: never shown.
  store.workerList = store.workerList.map((w) => ({ ...w, name: w.id }));
  store.changed();
  await waitFor(() => expect(row(/^homelab/)).toHaveTextContent("This computer · ~/infra/homelab"));
  expect(chat.getByRole("group", { name: "Host: This computer" })).toBeInTheDocument();
});

const pickRun = async (user: Awaited<ReturnType<typeof project>>["user"], name: string) => {
  await user.click(await newChatScreen().findByRole("button", { name: /^Host: / }));
  const sheet = within(await screen.findByRole("dialog", { name: `Start ${name} on` }));
  return { sheet, row: sheet.getByRole("option", { name: /^New GitHub run/ }) };
};
const newIn = (user: Awaited<ReturnType<typeof project>>["user"]) => user.click(within(document.querySelector<HTMLElement>(".screen--project .screen__head")!).getByRole("button", { name: "New agent" }));

test("a new run is picked among the hosts, by its project's name or one typed, and the run going as any worker", async () => {
  const { user } = await project("vendetta", () => mock("/runs"));
  await newIn(user);
  const chat = newChatScreen();
  const { sheet, row: run } = await pickRun(user, "vendetta");
  // The run going is a host like any other; a new one is offered after the hosts.
  expect(sheet.getAllByRole("option").map((o) => o.querySelector(".item__title")!.textContent)).toEqual(["desk", "gpu-rig", "mac-mini", "github-login", "New GitHub run"]);
  expect(run).toHaveTextContent(/^New GitHub runStarts one for this agent$/);
  await user.click(run);
  await chat.findByRole("button", { name: "Host: New GitHub run" });
  expect(placeNote()).toHaveTextContent("Starts a new GitHub run first");
  // Its worker takes the coordinator's login: none is picked here.
  expect(chat.queryByRole("button", { name: /^Login/ })).toBeNull();
  const name = chat.getByRole("textbox", { name: "Run name" });
  expect(name).toHaveAttribute("placeholder", "Run name, or the project's");
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Fix the login");
  const start = chat.getByRole("button", { name: "Start the agent in vendetta" });
  expect(start).toBeEnabled();
  // A name no run can have says why and starts nothing.
  await user.type(name, "Fix login");
  expect(name).toBeInvalid();
  expect(name).toHaveAccessibleDescription("A run's name has only a-z, 0-9 and -.");
  expect(start).toBeDisabled();
  await user.clear(name);
  await user.type(name, "fix-login");
  expect(name).toBeValid();
  await user.click(start);
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("vendetta"), place: "desk/github-fix-login" })]));
  expect((await launched())[0]).not.toHaveProperty("login");
});

test("a run that cannot start says why in its row, and settings offer no new run as a default", async () => {
  const { user } = await project("peak-coach", () => mock("/runs"));
  await newIn(user);
  const { row: run } = await pickRun(user, "peak-coach");
  expect(run).toBeDisabled();
  expect(run).toHaveTextContent("me/peak-coach has no .github/workflows/vendetta.yml on its default branch, main");
  await user.keyboard("{Escape}");
  await user.click(newChatScreen().getByRole("button", { name: "Cancel" }));
  await user.click(screen.getByRole("button", { name: "Project actions" }));
  await user.click(await screen.findByRole("menuitem", { name: "Settings…" }));
  await waitFor(() => expect(screen.getByRole("textbox", { name: "Project name" })).toHaveValue("peak-coach"));
  const settings = within(screen.getByRole("dialog", { name: "Project settings" }));
  expect(settings.getAllByRole("option")).toHaveLength(3);
  expect(settings.queryByRole("option", { name: /GitHub run/ })).toBeNull();
});

test("a chat shows the steps of making its run, why one failed with Retry, then the run it is on", async () => {
  const { user } = await project("vendetta", async () => {
    await mock("/runs");
    await mock("/start?step=20&hold=enroll");
  });
  const begin = async () => {
    await newIn(user);
    await user.click((await pickRun(user, "vendetta")).row);
    await user.type(newChatScreen().getByRole("textbox", { name: "First message" }), "Fix the login");
    await user.click(newChatScreen().getByRole("button", { name: "Start the agent in vendetta" }));
  };
  const card = () => document.querySelector<HTMLElement>(".start")!;
  await begin();
  await waitFor(() => expect(card()).toHaveTextContent("Waiting for github-vendetta…Step 2 of 3"));
  // Its header and row say where already, as they will once it runs.
  const says = (at: Element | null | undefined) => {
    expect(at).toHaveTextContent("github-vendetta");
    expect(within(at as HTMLElement).getByRole("img", { name: "GitHub run" })).toBeInTheDocument();
  };
  says(document.querySelector(".chat__place"));
  go("#/project/vendetta");
  says(await waitFor(() => all(".row__place").find((el) => el.textContent?.includes("github-vendetta")) ?? Promise.reject(new Error("no row"))));
  history.back();
  await waitFor(() => expect(card()).not.toBeNull());
  await mock("/start?step=20&go");
  await waitFor(() => expect(document.querySelector(".chat__place")).toHaveTextContent("github-vendetta"));
  await waitFor(() => expect(card()).toBeNull());
  await waitFor(() => says(document.querySelector(".chat__place")));

  await mock("/start?step=20&scenario=run_failed");
  go("#/project/vendetta");
  await screen.findByRole("heading", { level: 1, name: "vendetta" });
  await begin();
  await waitFor(() => expect(card()).toHaveTextContent("The agent didn't startStarting github-vendetta-2 failed: The workflow vendetta.yml ended before its worker linked"));
  expect(document.querySelector(".chat__place")).toHaveTextContent("github-vendetta-2");
  await user.click(within(card()).getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(card()?.textContent ?? "").not.toContain("didn't start"));
});

/** Lists each project's places again as `change` leaves them, as a `projects` event would. */
async function relist(change: (choices: { runs?: unknown[]; projects: { name: string; places: { place: string; kind?: string }[] }[] }) => void) {
  const { store } = await import("../model/store");
  const { parseProjects } = await import("../kit/support");
  const outcome = await store.call("agents", "projects", {}, 8);
  const choices = structuredClone((outcome as { value: Parameters<typeof change>[0] }).value);
  change(choices);
  store.projects = parseProjects(choices);
  store.changed();
}
const vendettaOf = <P extends { name: string }>(choices: { projects: P[] }) => choices.projects.find((p) => p.name === "vendetta")!;

test("picking the new run again keeps its name typed, and a name already going says the agent joins it", async () => {
  const { user } = await project("vendetta", () => mock("/runs"));
  await newIn(user);
  await user.click((await pickRun(user, "vendetta")).row);
  const name = newChatScreen().getByRole("textbox", { name: "Run name" });
  await user.type(name, "login");
  expect(placeNote()).toHaveTextContent(/^The agent joins github-login$/);
  await user.click((await pickRun(user, "vendetta")).row);
  expect(newChatScreen().getByRole("textbox", { name: "Run name" })).toHaveValue("login");
});

test("a start on a run already going shows its mark, picked or named", async () => {
  const { user } = await project("vendetta", async () => {
    await mock("/runs");
    await mock("/start?hold=launching");
  });
  for (const named of [false, true]) {
    go("#/project/vendetta");
    await screen.findByRole("heading", { level: 1, name: "vendetta" });
    await newIn(user);
    const { sheet, row } = await pickRun(user, "vendetta");
    await user.click(named ? row : sheet.getByRole("option", { name: /^github-login/ }));
    if (named) await user.type(newChatScreen().getByRole("textbox", { name: "Run name" }), "login");
    await user.type(newChatScreen().getByRole("textbox", { name: "First message" }), "Fix the login");
    await user.click(newChatScreen().getByRole("button", { name: "Start the agent in vendetta" }));
    await waitFor(() => expect(document.querySelector(".start")).toHaveTextContent("Starting the agent on github-login…"));
    const place = document.querySelector<HTMLElement>(".chat__place")!;
    expect(place).toHaveTextContent("github-login");
    expect(within(place).getByRole("img", { name: "GitHub run" })).toBeInTheDocument();
  }
});

test("a new run whose offer goes while it is chosen keeps its name and mark, with its kind or without", async () => {
  const { user } = await project("vendetta", () => mock("/runs"));
  await newIn(user);
  await user.click((await pickRun(user, "vendetta")).row);
  const host = () => newChatScreen().getByRole("button", { name: "Host: New GitHub run" });
  expect(host().querySelector(".run-mark")).not.toBeNull();
  for (const kindToo of [false, true]) {
    await relist((choices) => {
      const at = vendettaOf(choices);
      at.places = at.places.filter((p) => p.kind !== "run");
      if (kindToo) delete choices.runs;
    });
    await waitFor(() => expect(placeNote()).toHaveTextContent("New GitHub run is no longer listed"));
    expect(host().querySelector(".run-mark")).not.toBeNull();
  }
});

test("a run going shows its mark and offers no login; ended while chosen, it is no longer listed and still offers none", async () => {
  const { user } = await project("vendetta", () => mock("/runs"));
  await newIn(user);
  const { sheet } = await pickRun(user, "vendetta");
  await user.click(sheet.getByRole("option", { name: /^github-login/ }));
  const host = () => newChatScreen().getByRole("button", { name: "Host: github-login" });
  expect(host().querySelector(".run-mark")).not.toBeNull();
  expect(newChatScreen().queryByRole("button", { name: /^Login/ })).toBeNull();
  const { store } = await import("../model/store");
  store.workerList = store.workerList.filter((w) => w.name !== "github-login");
  await relist((choices) => {
    const at = vendettaOf(choices);
    at.places = at.places.filter((p) => p.place !== "github-login");
  });
  await waitFor(() => expect(placeNote()).toHaveTextContent("github-login is no longer listed"));
  expect(host().querySelector(".run-mark")).not.toBeNull();
  expect(newChatScreen().queryByRole("button", { name: /^Login/ })).toBeNull();
});

test("the panel of a chat on a run draws its mark, and of one starting says so and asks for no records", async () => {
  const { user } = await project("vendetta", async () => {
    await mock("/runs");
    await mock("/start?step=20&hold=enroll");
  });
  go("#/topic/t2");
  await screen.findByRole("main", { name: "Fix the HUD resize" });
  const about = await openAbout(user, "Fix the HUD resize");
  const host = within(about).getByText("github-login").closest("dd")!;
  expect(host.querySelector(".run-mark")).not.toBeNull();
  expect(within(about).queryByRole("button", { name: "github-login" })).toBeNull();
  await user.keyboard("{Escape}");

  const infos = agentsSent("info");
  go("#/project/vendetta");
  await screen.findByRole("heading", { level: 1, name: "vendetta" });
  await newIn(user);
  await user.click((await pickRun(user, "vendetta")).row);
  await user.type(newChatScreen().getByRole("textbox", { name: "First message" }), "Fix the login");
  await user.click(newChatScreen().getByRole("button", { name: "Start the agent in vendetta" }));
  await waitFor(() => expect(document.querySelector(".start")).toHaveTextContent("Waiting for github-vendetta…"));
  const asked = infos.length;
  await user.click(chatTitle());
  await user.click(await screen.findByRole("menuitem", { name: "Details" }));
  const starting = await waitFor(() => document.querySelector<HTMLElement>(".about-sheet") ?? Promise.reject(new Error("no sheet")));
  expect(starting).toHaveTextContent("Waiting for github-vendetta…");
  expect(starting).not.toHaveTextContent(/no conversation|Not recorded/);
  await user.click(within(starting).getByRole("button", { name: "Usage details" }));
  const usage = await waitFor(() => document.querySelector<HTMLElement>(".dialog--usage") ?? Promise.reject(new Error("no usage")));
  expect(usage).toHaveTextContent("Waiting for github-vendetta…");
  expect(within(usage).queryByRole("button", { name: "Try again" })).toBeNull();
  expect(infos).toHaveLength(asked);
  // Once it runs, its records are read.
  await mock("/start?step=20&go");
  await waitFor(() => expect(infos.length).toBeGreaterThan(asked));
  await waitFor(() => expect(usage).not.toHaveTextContent("Waiting for"));
});

test("a run's mark is only ever a picture: nothing of a plugin's SVG joins the page", async () => {
  const { store } = await openApp("#/", { before: () => mock("/runs") });
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><script>alert(2)</script><image href="https://evil.example/x.png"/></svg>") , url("https://evil.example/y.png`;
  store.takeWorkers(store.workerList.map((w) => (w.run ? { ...w, run: { ...w.run, svg } } : w)));
  store.changed();
  const mark = await waitFor(() => all(".run-mark")[0] ?? Promise.reject(new Error("no mark")));
  expect(mark.childNodes).toHaveLength(0);
  expect(document.querySelector("[onload], .run-mark script, .run-mark image")).toBeNull();
  await waitFor(() => {
    const drawn = all(".run-mark")[0].getAttribute("style")!;
    // One data URL, whose own quotes alone are quotes: nothing in the SVG ends it for a second image.
    expect(drawn).toContain("evil.example");
    expect(drawn).not.toContain("https://");
    expect(drawn.match(/"/g)).toHaveLength(2);
  });
});
