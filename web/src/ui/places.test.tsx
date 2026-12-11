// Projects across places, at phone width, as iOS shows them: a new agent offers its project's
// default place, with a sheet of every place and why one refuses; a project's settings set its
// name, colour, and default place; and a project in several checkouts lists each one's chats
// under its branch, each row naming its folder and branch (mock/projects.ts).
// How a narrow row cuts its folder is layout: e2e/places.spec.ts.
import { expect, test } from "vitest";
import { agentsSent, all, go, launched, mock, newChatScreen, openApp, poll, recordId, screen, waitFor, within } from "../test/app";

const PHONE = { width: 390, height: 844 };

/** A project's page; a phone shows the connection on home only, where `openApp` waits for it. */
async function project(name: string, before?: () => Promise<unknown>) {
  const app = await openApp("#/", { ...PHONE, before });
  go(`#/project/${name}`);
  await screen.findByRole("heading", { level: 1, name });
  return app;
}

const placeNote = () => document.querySelector(".place-line__note");

test("a new agent starts on its project's default place, or another picked from its places", async () => {
  const { user } = await project("acme-art.shop");
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  // Its default, gpu-rig, has no checkout yet: it clones there first.
  await user.click(await chat.findByRole("button", { name: "Place: gpu-rig" }));
  expect(placeNote()).toHaveTextContent("Clones acme-art.shop there first");
  const sheet = within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" }));
  const places = sheet.getAllByRole("option");
  expect(places).toHaveLength(3);
  expect(places[0]).toHaveTextContent("gpu-rig");
  expect(places[0]).toHaveTextContent("Default");
  expect(places[0]).toHaveTextContent("Linux · gpu, big");
  expect(places[0]).toHaveAttribute("aria-selected", "true");
  expect(places[1]).toHaveTextContent("This host");
  expect(places[1]).toHaveTextContent("In ~/projects/acme-art.shop");
  // mac-mini cannot reach its remote: it says why and cannot be picked.
  expect(places[2]).toHaveTextContent("forge.example does not answer from mac-mini");
  expect(places[2]).toBeDisabled();
  await user.click(places[1]);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Start acme-art.shop on" })).toBeNull());
  await chat.findByRole("button", { name: "Place: This host" });
  expect(placeNote()).toHaveTextContent("In ~/projects/acme-art.shop");
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Check the cart");
  await user.click(chat.getByRole("button", { name: "Start in acme-art.shop" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("acme-art.shop"), place: "host", prompt: "Check the cart" })]));
});

test("a project whose default place refuses says why and waits for another", async () => {
  const { user } = await project("kernel-notes");
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await chat.findByRole("button", { name: "Place: mac-mini" });
  expect(chat.getByRole("alert")).toHaveTextContent("Can't start here: forge.example does not answer from mac-mini");
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Read the notes");
  expect(chat.getByRole("button", { name: "Start in kernel-notes" })).toBeDisabled();
  await user.click(chat.getByRole("button", { name: "Place: mac-mini" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start kernel-notes on" })).getByRole("option", { name: /This host/ }));
  await user.click(chat.getByRole("button", { name: "Start in kernel-notes" }));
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
  await waitFor(() => expect(dialog.getByRole("option", { name: /This host/ })).toHaveAttribute("aria-selected", "true"));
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

test("a project in several checkouts lists all its chats beneath it, each row with its folder and branch", async () => {
  // The first snapshot has them.
  await openApp("#/", { ...PHONE, before: () => mock("/checkouts") });
  // Home: the project's chats beneath it, with no heading per checkout or worktree.
  const home = document.querySelector<HTMLElement>(".sidebar")!;
  const where = (text: string) => all(".row__where", home).filter((el) => el.textContent?.includes(text));
  await waitFor(() => expect(where("places · places").length).toBeGreaterThan(0));
  expect(within(home).queryByRole("heading", { name: "places" })).toBeNull();
  // Each row: its folder and branch.
  const first = where("places · places")[0];
  expect(first).toHaveAttribute("title", "~/projects/vendetta-wt/places · places");
  expect(first.querySelector(".row__where-last")).toHaveTextContent(/^places$/);
  expect(first.querySelector(".row__where-branch")).toHaveTextContent(/^places$/);
  expect(where("vendetta · main")[0]).toHaveAttribute("title", "~/projects/vendetta · main");
  // Its page: one section of agents, those in the worktree among those on main.
  go("#/project/vendetta");
  const agents = await screen.findByRole("region", { name: "Agents" });
  expect(screen.queryByRole("region", { name: "places" })).toBeNull();
  expect(screen.queryByRole("region", { name: "main" })).toBeNull();
  const inAgents = (text: string) => all(".row__where", agents).filter((el) => el.textContent?.includes(text));
  await waitFor(() => expect(inAgents("vendetta · main").length).toBeGreaterThan(0));
  expect(inAgents("places · places").length).toBeGreaterThan(0);
});

test("a new manager for chosen chats offers its project's places, its refusing default holding Start", async () => {
  const { user } = await openApp("#/", PHONE);
  // After open, which resets the mock; the dialog reads the projects as it opens.
  await mock("/default-place?project=peak-coach&place=mac-mini");
  await user.click(screen.getAllByRole("button", { name: "More" })[0]);
  await user.click(await screen.findByRole("menuitem", { name: "Select agents" }));
  await user.click(await screen.findByRole("checkbox", { name: "Select Training coach" }));
  await user.click(screen.getByRole("button", { name: "New Manager" }));
  const dialog = within(await screen.findByRole("dialog", { name: "New manager" }));
  // It starts where its team runs: peak-coach, whose default is mac-mini now.
  await waitFor(() => expect(dialog.getByRole("option", { name: /peak-coach/ })).toHaveAttribute("aria-selected", "true"));
  await dialog.findByRole("button", { name: "Place: mac-mini" });
  expect(dialog.getByRole("alert")).toHaveTextContent("Can't start here: forge.example does not answer from mac-mini");
  expect(dialog.getByRole("button", { name: "Start manager" })).toBeDisabled();
  await user.click(dialog.getByRole("button", { name: "Place: mac-mini" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start peak-coach on" })).getByRole("option", { name: /This host/ }));
  await dialog.findByRole("button", { name: "Place: This host" });
  await user.click(dialog.getByRole("button", { name: "Start manager" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("peak-coach"), place: "host", manager: true })]));
});

test("a project's actions on a phone are in one menu beside its pin", async () => {
  const { user } = await project("vendetta");
  const head = within(document.querySelector<HTMLElement>(".screen__head")!);
  expect(head.getByRole("button", { name: "Pin project" })).toBeInTheDocument();
  await user.click(head.getByRole("button", { name: "Project actions" }));
  expect(await screen.findByRole("menuitem", { name: "Settings…" })).toBeInTheDocument();
  expect(screen.getByRole("menuitem", { name: "Run in a sandbox" })).toBeInTheDocument();
});

test("hosts first, then the project's sandbox: one with no checkout clones there first, one not linked says why quietly", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: "Place: gpu-rig" }));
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
  expect(places[5]).toHaveTextContent("On this host · Linux");
  expect(places[5]).toHaveTextContent("Made first, with its own clone");
  await user.click(places[5]);
  await waitFor(() => expect(chat.getByRole("button", { name: "Place: acme-art-shop" })).toHaveTextContent("In a new sandbox"));
  expect(placeNote()).toHaveTextContent("Makes a sandbox for acme-art.shop on this host first");
  await user.click(chat.getByRole("button", { name: "Place: acme-art-shop" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" })).getAllByRole("option")[3]);
  await chat.findByRole("button", { name: "Place: mac" });
  expect(placeNote()).toHaveTextContent("Clones acme-art.shop there first");
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Build it on the Mac");
  await user.click(chat.getByRole("button", { name: "Start in acme-art.shop" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: recordId("acme-art.shop"), place: "mac", prompt: "Build it on the Mac" })]));
});

test("Chats offers each place of the fleet that does not refuse, and starts there by its id", async () => {
  const { user } = await project("Chats", () => mock("/chats-places"));
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: "Place: This host" }));
  const sheet = within(await screen.findByRole("dialog", { name: "Start Chats on" }));
  // mac-mini refuses: Chats does not offer it.
  await waitFor(() => expect(sheet.getAllByRole("option")).toHaveLength(2));
  const places = sheet.getAllByRole("option");
  expect(places[0]).toHaveTextContent("This host");
  expect(places[1]).toHaveTextContent("vm");
  expect(places[1]).toHaveTextContent("Its own Chats");
  expect(places[1]).toBeEnabled();
  await user.click(places[1]);
  await chat.findByRole("button", { name: "Place: vm" });
  expect(placeNote()).toHaveTextContent("Its own Chats");
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Hello vm");
  await user.click(chat.getByRole("button", { name: "Start in Chats" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ project_id: "chats", place: "vm", prompt: "Hello vm" })]));
});

test("Chats on this host names no place", async () => {
  const { user } = await project("Chats", () => mock("/chats-places"));
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await chat.findByRole("button", { name: "Place: This host" });
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Hello here");
  await user.click(chat.getByRole("button", { name: "Start in Chats" }));
  await poll(launched, (l) => expect(l).toHaveLength(1));
  const [launch] = await launched();
  expect(launch).not.toHaveProperty("place");
  expect(launch).not.toHaveProperty("project_id");
  expect(launch).toMatchObject({ prompt: "Hello here" });
});

test("a place's rules gray a denied harness and login with the reason, and a place change re-grays and moves the pick", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  // gpu-rig allows everything: omp offers each login it runs on, its default picked; the models are that login's.
  await user.click(await chat.findByRole("button", { name: /^Provider: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "OMP" }));
  await user.click(await chat.findByRole("button", { name: "Login: Claude · This worker" }));
  const logins = await screen.findAllByRole("menuitemradio");
  expect(logins.map((l) => l.textContent)).toEqual(["Claude · This worker", "Claude · Coordinator", "ChatGPT · This worker", "ChatGPT · Coordinator", "omp's own login"]);
  expect(logins.every((l) => !(l as HTMLButtonElement).disabled)).toBe(true);
  await user.click(screen.getByRole("menuitemradio", { name: "ChatGPT · This worker" }));
  await user.click(chat.getByRole("button", { name: /^Model and effort: / }));
  const models = within(await screen.findByRole("dialog", { name: "Model and effort" }));
  expect(within(models.getByRole("radiogroup", { name: "Model" })).getAllByRole("radio").map((r) => r.textContent)).toEqual(["Default", "openai-codex/gpt-5.5", "Other…"]);
  await user.click(models.getByRole("button", { name: "Done" }));
  await user.click(chat.getByRole("button", { name: "Login: ChatGPT · This worker" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "Claude · This worker" }));
  // The Mac denies omp Claude from this worker: the pick moves to its default there, the denied login grayed with why.
  await user.click(chat.getByRole("button", { name: "Place: gpu-rig" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" })).getAllByRole("option")[3]);
  await chat.findByRole("button", { name: "Place: mac" });
  // Under the place, one muted line each: the harnesses it refuses, then the chosen harness's logins.
  expect(all("p", chat.getByTestId("new-chat-placement")).map((p) => p.textContent)).toEqual([
    "Claude can't start here: Claude stays off the Mac",
    "Claude · This worker can't be used here: The Mac uses the coordinator's Claude",
  ]);
  await user.click(await chat.findByRole("button", { name: "Login: Claude · Coordinator" }));
  const own = await screen.findByRole("menuitemradio", { name: /Claude · This worker/ });
  expect(own).toBeDisabled();
  expect(own).toHaveTextContent("The Mac uses the coordinator's Claude");
  await user.keyboard("{Escape}");
  // Claude itself stays off the Mac: grayed with the reason, the server's default too, which is Claude.
  await user.click(chat.getByRole("button", { name: /^Provider: / }));
  const claude = await screen.findByRole("menuitemradio", { name: /^Claude/ });
  expect(claude).toBeDisabled();
  expect(claude).toHaveTextContent("Claude stays off the Mac");
  expect(screen.getByRole("menuitemradio", { name: /^Default/ })).toBeDisabled();
  await user.keyboard("{Escape}");
  // The place's default goes unnamed, as a start without a login takes it; another pick is sent.
  await user.click(chat.getByRole("button", { name: "Login: Claude · Coordinator" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "omp's own login" }));
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Build it on the Mac");
  await user.click(chat.getByRole("button", { name: "Start in acme-art.shop" }));
  await poll(launched, (l) => expect(l).toEqual([expect.objectContaining({ place: "mac", provider: "omp", login: { provider: "native", source: "own" } })]));
});

test("a place that denies the chosen harness moves it to one it allows", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await chat.findByRole("button", { name: "Provider: Claude" });
  await user.click(await chat.findByRole("button", { name: "Place: gpu-rig" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" })).getAllByRole("option")[3]);
  await waitFor(() => expect(chat.queryByRole("button", { name: "Provider: Claude" })).toBeNull());
  expect(chat.getByRole("button", { name: /^Login: / })).not.toHaveTextContent("Claude");
});

test("a login the new place refuses gives way to the preselected one, and stays given up back on the old place", async () => {
  const { user } = await project("acme-art.shop");
  await mock("/fleet-places");
  await user.click(within(screen.getByRole("navigation", { name: "Project shortcuts" })).getByRole("button", { name: "New agent" }));
  const chat = newChatScreen();
  await user.click(await chat.findByRole("button", { name: /^Provider: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "OMP" }));
  // The chip names it after a muted "Login".
  expect(await chat.findByRole("button", { name: "Login: Claude · This worker" })).toHaveTextContent(/^Login Claude · This worker/);
  await user.click(chat.getByRole("button", { name: "Login: Claude · This worker" }));
  await user.click(await screen.findByRole("menuitemradio", { name: "ChatGPT · Coordinator" }));
  // Another harness starts on its own default login.
  await user.click(chat.getByRole("button", { name: /^Provider: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "Codex" }));
  await chat.findByRole("button", { name: "Login: ChatGPT · This worker" });
  await user.click(chat.getByRole("button", { name: /^Provider: / }));
  await user.click(await screen.findByRole("menuitemradio", { name: "OMP" }));
  await chat.findByRole("button", { name: "Login: Claude · This worker" });
  // On gpu-rig everything is allowed: no lines. The Mac refuses that pick; back on gpu-rig, the preselected one stays.
  expect(chat.queryByTestId("new-chat-placement")).not.toBeInTheDocument();
  await user.click(chat.getByRole("button", { name: "Place: gpu-rig" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" })).getAllByRole("option")[3]);
  await chat.findByRole("button", { name: "Login: Claude · Coordinator" });
  await user.click(chat.getByRole("button", { name: "Place: mac" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Start acme-art.shop on" })).getAllByRole("option")[0]);
  await chat.findByRole("button", { name: "Login: Claude · This worker" });
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Check the cart");
  await user.click(chat.getByRole("button", { name: "Start in acme-art.shop" }));
  // Always named, the preselected one too.
  await poll(launched, (l) => expect(l).toEqual([{ project_id: recordId("acme-art.shop"), provider: "omp", login: { provider: "claude", source: "own" }, prompt: "Check the cart" }]));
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
  const { withoutRefusalCode } = await import("../model/slices/agents");
  const outcome = await store.createAgent({ project_id: recordId("acme-art.shop"), place: "mac", provider: "omp", login: { provider: "claude", source: "own" }, prompt: "Hi" });
  expect(outcome).toMatchObject({ kind: "failed", message: "omp's own Claude login may not be used on mac: The Mac uses the coordinator's Claude" });
  expect(withoutRefusalCode("login_sandbox: a sandbox's agents take the logins its Sharing grants")).toBe("a sandbox's agents take the logins its Sharing grants");
  // Another error keeps its subject.
  expect(withoutRefusalCode("codex: no such model")).toBe("codex: no such model");
});
