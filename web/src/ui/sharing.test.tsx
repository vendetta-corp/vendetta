// Sandbox projects, shares, and what is shared against the mock's sharing world
// (mock/sharing.ts): this device's person is the admin, Georgi; Ana shares
// "recipes", Boris is unreachable; groceries is shared out to Ana. Only whole
// projects are shared, in full. The Sharing lists, pickers, and project screens
// read the shared fixture (fixtures/kit/people_overview.json, mock/people.ts).
import { describe, expect, test } from "vitest";
import { agentsSent, all, go, mock, openApp, poll, row, screen, sentFrames, waitFor, within, type OpenOptions } from "../test/app";

/** Opens the app with sharing on, after the mock paths in `setup`. */
const open = (route = "#/", setup: string[] = [], options: OpenOptions = {}) =>
  openApp(route, {
    ...options,
    before: async () => {
      await mock("/sharing?on");
      for (const path of setup) await mock(path);
    },
  });

/** The topmost open dialog. */
const dialogEl = () => all("dialog[open]").at(-1)!;
const dialog = () => within(dialogEl());
const named = (name: string | RegExp) => within(screen.getByRole("dialog", { name }));
const rowGone = (title: string) => () => expect(() => row(title)).toThrow();
type User = Awaited<ReturnType<typeof openApp>>["user"];

async function sandboxSheet(user: User) {
  await user.click(await screen.findByRole("button", { name: "Sandbox…" }));
  await waitFor(() => expect(dialogEl()).toBeDefined());
}
async function newProject(user: User) {
  await user.click(within(document.querySelector<HTMLElement>(".sidebar__head")!).getByRole("button", { name: "More" }));
  await user.click(await screen.findByRole("menuitem", { name: "New project" }));
  await waitFor(() => expect(dialog().getByLabelText("Project name")).toBeInTheDocument());
}
const fact = (label: string) => all(".facts div", dialogEl()).find((el) => el.textContent?.includes(label))?.querySelector("dd");

describe("a project shared before any agent ran in it", () => {
  test("is on home and in New agent, and an agent starts in it at the sharer's", async () => {
    const creates = agentsSent("create");
    const { user } = await open();
    await waitFor(() => expect(within(document.querySelector<HTMLElement>(".sidebar")!).getAllByText(/qa-hello/).length).toBeGreaterThan(0));
    await user.click(screen.getAllByRole("button", { name: "New agent" })[0]);
    const chat = within(await screen.findByRole("dialog", { name: "New chat" }));
    await user.click(chat.getByRole("button", { name: /^Project: / }));
    const option = await chat.findByRole("option", { name: /qa-hello/ });
    expect(option).toHaveTextContent("Shared by Ana");
    await user.click(option);
    await user.type(chat.getByRole("textbox", { name: "First message" }), "Say hello");
    await user.click(chat.getByRole("button", { name: /^Start in qa-hello/ }));
    await waitFor(() => expect(creates[0]).toMatchObject({ project: "qa-hello", group: "g-peer-ana-qa-hello" }));
  });
});

describe("a project shared with this person", () => {
  test("is one project in the projects view, its exited conversations history alone lists counted there", async () => {
    const { user } = await open();
    await user.click(within(screen.getByRole("radiogroup", { name: "Layout" })).getByRole("radio", { name: "Projects" }));
    const names = (re: RegExp) => all(".sidebar .project-row .row__title").filter((el) => re.test(el.textContent ?? ""));
    await waitFor(() => expect(names(/^trip · Boris$/)).toHaveLength(1));
    // History loaded: this person's own recipes, only history knows, stays apart from Ana's.
    await waitFor(() => expect(names(/^recipes$/)).toHaveLength(1));
    expect(names(/^recipes · Ana$/)).toHaveLength(1);
    expect(names(/^trip$/)).toHaveLength(0);
    const trip = names(/^trip · Boris$/)[0].closest<HTMLElement>(".project-row")!;
    await waitFor(() => expect(trip.querySelector(".state-counts")).toHaveAttribute("aria-label", expect.stringMatching(/1 exited$/)));
    // Entered, its exited conversation is there to resume.
    await user.click(trip.querySelector<HTMLElement>(".row__link")!);
    await waitFor(() => expect(within(document.querySelector<HTMLElement>(".sidebar")!).getByText("Book the hostel")).toBeInTheDocument());
  });
});

describe("a sandbox project never finished", () => {
  test("reads not finished, and Finish creating makes its sandbox", async () => {
    const { user } = await open("#/project/half-made");
    await sandboxSheet(user);
    await waitFor(() => expect(dialog().getByText("Not finished")).toBeInTheDocument());
    expect(dialog().getByText(/Its sandbox was never finished/)).toBeInTheDocument();
    expect(dialog().queryByRole("button", { name: "Start" })).toBeNull();
    expect(dialog().queryByRole("button", { name: "Recreate" })).toBeNull();
    await user.click(dialog().getByRole("button", { name: "Finish creating" }));
    await waitFor(() => expect(dialogEl().querySelector(".job.is-done")).not.toBeNull(), { timeout: 15_000 });
    await waitFor(() => expect(dialog().getAllByText(/Running/).length).toBeGreaterThan(0));
  });

  test("a refused removal says why in its dialog", async () => {
    const { user } = await open("#/project/half-made", ["/fail?request=projects.remove&message=half-made%20is%20busy%20right%20now"]);
    await sandboxSheet(user);
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Remove" })));
    const remove = () => named(/Remove half-made/);
    await waitFor(() => expect(screen.getByRole("dialog", { name: /Remove half-made/ }).querySelector(".confirm__items li")).not.toBeNull());
    await user.click(remove().getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(remove().getByRole("alert")).toHaveTextContent(/^half-made is busy right now$/));
  });

  test("Run in a sandbox starts from the project's folder, as people type it", async () => {
    const { user } = await open("#/project/shop");
    await user.click(await screen.findByRole("button", { name: "Run in a sandbox" }));
    await waitFor(() => expect((dialog().getByLabelText("Folder") as HTMLInputElement).value).toMatch(/\/shop$/));
    expect(dialog().getByLabelText("Folder")).not.toHaveValue("shop");
  });
});

describe("sandbox projects", () => {
  test("the sandbox panel offers what its state allows, as on iOS: Stop and Update Vendetta inside while running, Start and Fetch branches once stopped", async () => {
    let { user } = await open("#/project/groceries");
    await sandboxSheet(user);
    await waitFor(() => expect(dialog().getAllByText(/Running/).length).toBeGreaterThan(0));
    await waitFor(() => expect(dialog().getByRole("button", { name: "Stop" })).toBeInTheDocument());
    expect(dialog().queryByRole("button", { name: "Start" })).toBeNull();
    expect(dialog().getByRole("button", { name: "Fetch branches" })).toBeInTheDocument();
    expect(dialog().getByRole("button", { name: "Update Vendetta inside" })).toBeInTheDocument();
    await user.click(dialog().getByRole("button", { name: "Close" }));
    ({ user } = await open("#/project/garden"));
    await sandboxSheet(user);
    await waitFor(() => expect(dialog().getByRole("button", { name: "Start" })).toBeInTheDocument());
    expect(dialog().queryByRole("button", { name: "Stop" })).toBeNull();
    expect(dialog().getByRole("button", { name: "Fetch branches" })).toBeInTheDocument();
  });

  test("a sandbox project's panel stops and starts it", async () => {
    const { user } = await open("#/project/groceries");
    await sandboxSheet(user);
    await waitFor(() => expect(dialog().getAllByText(/Running/).length).toBeGreaterThan(0));
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Stop" })));
    await waitFor(() => expect(dialog().getByText("Stopped", { exact: true })).toBeInTheDocument());
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Start" })));
    await waitFor(() => expect(dialog().getAllByText(/Running/).length).toBeGreaterThan(0));
  });

  test("recreating a running sandbox asks first, then stops and recreates it", async () => {
    const { user } = await open("#/project/groceries");
    await sandboxSheet(user);
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Recreate" })));
    const confirm = () => named("Recreate groceries?");
    await waitFor(() => expect(confirm().getByText(/It stops first, so its agents end\./)).toBeInTheDocument());
    await user.click(confirm().getByRole("button", { name: "Stop and recreate" }));
    await waitFor(() => expect(document.querySelector(".job.is-done")).not.toBeNull(), { timeout: 15_000 });
    expect(screen.queryAllByText(/pass --stop|stop it first/)).toHaveLength(0);
  });

  test("a sandbox being updated reads Updating and offers nothing until it runs again", async () => {
    const { user } = await open("#/project/garden", ["/sharing/updating?name=garden&state=updating"]);
    await sandboxSheet(user);
    const state = () => dialogEl().querySelector(".facts dd");
    await waitFor(() => expect(state()).toHaveTextContent(/^Updating$/));
    expect(dialog().getByText("Its sandbox is being made again.")).toBeInTheDocument();
    expect(dialog().getByText("It moves to the new image; its volumes and clone stay. Its conversations resume once it runs.")).toBeInTheDocument();
    for (const name of ["Start", "Stop", "Recreate", "Fetch branches", "Update Vendetta inside", "Finish creating", "Remove"]) expect(dialog().queryByRole("button", { name })).toBeNull();
    expect(dialog().queryByText("Not finished")).toBeNull();
    expect(dialog().queryByText(/recreate the sandbox to run its new image/)).toBeNull();
    await mock("/sharing/updating?name=garden&state=running");
    await waitFor(() => expect(state()).toHaveTextContent(/^Running$/), { timeout: 10_000 });
    await waitFor(() => expect(dialog().getByRole("button", { name: "Stop" })).toBeInTheDocument());
    expect(dialog().getByRole("button", { name: "Remove" })).toBeInTheDocument();
  });

  test("recreating reads Updating while its job runs, never Not finished", async () => {
    const { user } = await open("#/project/garden");
    await sandboxSheet(user);
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Recreate" })));
    await user.click(await waitFor(() => named("Recreate garden?").getByRole("button", { name: "Recreate" })));
    const panel = () => document.querySelector<HTMLElement>(".sandbox-panel")!;
    const state = () => panel()?.querySelector(".facts dd");
    await waitFor(() => expect(state()).toHaveTextContent(/^Updating$/));
    expect(within(panel()).queryByRole("button", { name: "Start" })).toBeNull();
    await waitFor(() => expect(panel().querySelector(".job.is-done")).not.toBeNull(), { timeout: 15_000 });
    await waitFor(() => expect(state()).toHaveTextContent(/^Running$/), { timeout: 10_000 });
    expect(within(panel()).queryByText("Not finished")).toBeNull();
  });

  test("the sheet says which host a sandbox runs on, and this host for one here once hosts are set up", async () => {
    let { user } = await open("#/project/garden");
    await sandboxSheet(user);
    await waitFor(() => expect(fact("Runs on")).toHaveTextContent(/^lab$/));
    await user.click(dialog().getByRole("button", { name: "Close" }));
    ({ user } = await open("#/project/groceries"));
    await sandboxSheet(user);
    await waitFor(() => expect(dialog().getAllByText(/Running/).length).toBeGreaterThan(0));
    await waitFor(() => expect(fact("Runs on")).toHaveTextContent(/^This host$/));
  });

  test("a new project runs on this host unless another host is picked, and a person's has none", async () => {
    const sent = sentFrames(["projects"]);
    const { user } = await open();
    await newProject(user);
    const runsOn = () => dialog().getByLabelText("Runs on") as HTMLSelectElement;
    await waitFor(() => expect([...runsOn().options].map((o) => o.textContent)).toEqual(["This host", "lab", "studio"]));
    expect(runsOn()).toHaveValue("");
    // Another person's project runs on this host: no hosts to pick.
    await user.selectOptions(await waitFor(() => dialog().getByLabelText("Whose project")), "ana");
    await waitFor(() => expect(dialog().queryByLabelText("Runs on")).toBeNull());
    await user.selectOptions(dialog().getByLabelText("Whose project"), "");
    await user.selectOptions(await waitFor(() => runsOn()), "lab");
    await waitFor(() => expect(dialog().getByText("Its sandbox runs on the host lab, over SSH.")).toBeInTheDocument());
    await user.type(dialog().getByLabelText("Project name"), "bench");
    await user.click(dialog().getByRole("button", { name: "Create" }));
    await waitFor(() => expect(dialogEl().querySelector(".job.is-done")).not.toBeNull(), { timeout: 15_000 });
    expect(sent.filter((f) => f.action === "create").map((f) => f.args)).toEqual([{ from: { new: "bench" }, host: "lab" }]);
    await user.click(dialog().getByRole("button", { name: "Done" }));
    // Its sheet says so, once its sandbox runs.
    go("#/project/bench");
    await sandboxSheet(user);
    await waitFor(() => expect(fact("Runs on")).toHaveTextContent(/^lab$/));
  });

  test("removing a project Vendetta made takes its folder, and says first what would be lost", async () => {
    const { user } = await open("#/project/garden");
    await sandboxSheet(user);
    await waitFor(() => expect(dialog().getAllByText(/watering-v2/).length).toBeGreaterThan(0));
    await user.click(dialog().getByRole("button", { name: "Remove" }));
    const remove = () => named(/Remove garden/);
    await waitFor(() => expect(remove().getByText("Its folder /home/georgi/projects/garden, which Vendetta made")).toBeInTheDocument());
    // Nothing to choose about a folder Vendetta made.
    expect(remove().queryAllByRole("switch")).toHaveLength(0);
    const alerts = () => remove().getAllByRole("alert").map((el) => el.textContent ?? "");
    await waitFor(() => expect(alerts().some((t) => t.includes("2 changes and 1 commit in /home/georgi/projects/garden aren't pushed anywhere and will be lost"))).toBe(true));
    expect(alerts().some((t) => t.includes("watering-v2"))).toBe(true);
    expect(remove().getByRole("button", { name: "Remove and lose it" })).toBeEnabled();
  });

  test("removing a project in a folder the person brought keeps it unless they say so", async () => {
    const { user } = await open("#/project/groceries");
    await sandboxSheet(user);
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Remove" })));
    const remove = () => named(/Remove groceries/);
    await waitFor(() => expect(remove().getByText("Your folder /home/georgi/projects/groceries stays")).toBeInTheDocument());
    const keep = () => remove().getByRole("switch", { name: "Also delete ~/projects/groceries" });
    expect(keep()).toHaveAttribute("aria-checked", "false");
    // Its words toggle it, as the switch does; the plan follows.
    await user.click(remove().getByText("Also delete ~/projects/groceries", { exact: true }));
    await waitFor(() => expect(keep()).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => expect(remove().getByText("Your folder /home/georgi/projects/groceries, as you asked")).toBeInTheDocument());
  });

  test("removing a sandbox lists its conversations, the running one as stopping, and deletes them with their chats", async () => {
    const { user } = await open("#/project/groceries");
    await waitFor(() => row("Pantry sync"));
    await sandboxSheet(user);
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Remove" })));
    const removeEl = () => screen.getByRole("dialog", { name: /Remove groceries/ });
    await waitFor(() => expect(all(".confirm__items li", removeEl()).some((el) => el.textContent?.includes("Its conversation Pantry sync, which runs: it stops"))).toBe(true));
    await user.click(within(removeEl()).getByRole("button", { name: "Remove" }));
    // Once done, nothing of it stays open.
    await waitFor(() => expect(all("dialog[open]")).toHaveLength(0), { timeout: 15_000 });
    // Nothing dead is left listed: its chat went with the sandbox.
    await waitFor(rowGone("Pantry sync"));
  });

  test("a host project offers Run in a sandbox; a folder that is not git asks first", async () => {
    const { user } = await open("#/project/vendetta");
    await user.click(await screen.findByRole("button", { name: "Run in a sandbox" }));
    expect(screen.queryByRole("button", { name: "Share" })).toBeNull();
    const folder = await waitFor(() => dialog().getByLabelText("Folder"));
    await user.clear(folder);
    await user.type(folder, "/home/georgi/projects/plain-notes");
    await user.click(dialog().getByRole("button", { name: "Run in a sandbox" }));
    await waitFor(() => expect(dialog().getByText(/is not a git repository/)).toBeInTheDocument());
    await user.click(dialog().getByRole("button", { name: "Make it a git repository" }));
    await waitFor(() => expect(dialogEl().querySelector(".job")).not.toBeNull());
    await waitFor(() => expect(dialogEl().querySelector(".job.is-done")).not.toBeNull(), { timeout: 15_000 });
  });

  test("a new sandbox project's failing step shows its output, and Retry runs it again", async () => {
    const { user } = await open("#/", ["/sharing/job-fail?step=image"]);
    await newProject(user);
    await user.click(dialog().getByRole("radio", { name: "Clone URL" }));
    await user.type(await waitFor(() => dialog().getByLabelText("Repository URL")), "https://git.example.com/me/shop.git");
    await waitFor(() => expect(dialog().getByText(/Makes ~\/projects\/shop/)).toBeInTheDocument());
    await user.click(dialog().getByRole("button", { name: "Create" }));
    await waitFor(() => expect(dialogEl().querySelector(".job__step.is-failed")).toHaveTextContent("Build the image"), { timeout: 15_000 });
    expect(dialogEl().querySelector(".job__error")).toHaveTextContent("no space left");
    await user.click(dialog().getByRole("button", { name: "Retry" }));
    await waitFor(() => expect(dialogEl().querySelector(".job.is-done")).not.toBeNull(), { timeout: 15_000 });
  });

  test("a name that is taken once folded is refused in the dialog, saying what it became", async () => {
    const { user } = await open();
    await newProject(user);
    await user.type(dialog().getByLabelText("Project name"), "Groceries");
    await waitFor(() => expect(dialog().getByText(/Makes ~\/projects\/groceries/)).toBeInTheDocument());
    await user.click(dialog().getByRole("button", { name: "Create" }));
    await waitFor(() => expect(dialog().getByRole("alert")).toHaveTextContent(/^“Groceries” becomes groceries, which is already a sandbox project$/));
    expect(dialogEl().querySelector(".job")).toBeNull();
    // Changing the name clears it.
    await user.type(dialog().getByLabelText("Project name"), " 2");
    await waitFor(() => expect(dialog().queryByRole("alert")).toBeNull());
  });

  test("the admin picks whose new project it is", async () => {
    const { user } = await open();
    await newProject(user);
    const whose = () => dialog().getByLabelText("Whose project") as HTMLSelectElement;
    await waitFor(() => expect([...whose().options].map((o) => o.textContent)).toEqual(["Georgi (you)", "Ana", "Boris", "Cleo"]));
  });
});

const head = () => within(document.querySelector<HTMLElement>(".chat__head")!);
const launchedGroup = async () => JSON.parse(await mock("/launches")).at(-1)?.group;
const messageBox = () => screen.queryByRole("textbox", { name: "Message" });
/** Every toast text the page shows from now on, each once. */
function watchToasts() {
  const seen: string[] = [];
  const observer = new MutationObserver(() => {
    for (const el of document.querySelectorAll<HTMLElement>(".toast")) {
      const text = el.textContent ?? "";
      if (text && el.dataset.seen !== text) {
        el.dataset.seen = text;
        seen.push(text);
      }
    }
  });
  observer.observe(document.body, { subtree: true, childList: true, characterData: true });
  return { seen, stop: () => observer.disconnect() };
}

describe("shares", () => {
  test("a chat in a shared project says who has the project, and its Share picks a person", async () => {
    const { user } = await open("#/topic/t9");
    await waitFor(() => expect(head().getByText("Shared with Ana")).toBeInTheDocument());
    await user.click(head().getByRole("button", { name: "Share project" }));
    await waitFor(() => expect(dialog().getByRole("heading", { name: "Share groceries" })).toBeInTheDocument());
    await waitFor(() => expect(dialog().getByRole("button", { name: /Boris/ })).toBeInTheDocument());
    expect(dialog().getByRole("button", { name: "Sharing for groceries" })).toBeInTheDocument();
  });

  test("a host chat has no Share", async () => {
    await open("#/topic/t4");
    await waitFor(() => expect(document.querySelector(".chat__head")).not.toBeNull());
    expect(head().queryByRole("button", { name: "Share project" })).toBeNull();
  });

  test("a person's prompt in a given chat is a card with their name", async () => {
    await open("#/topic/t9");
    await mock(`/sharing/prompt?topic=t9&text=${encodeURIComponent("Add rice too.")}`);
    const card = () => all(".chat__column .bubble--origin").find((el) => el.textContent?.includes("Add rice too."));
    await waitFor(() => expect(card()).toHaveTextContent("From"));
    expect(card()).toHaveTextContent("Ana");
  });

  test("a received project is its own group with its sharer; its chats take prompts and new agents", async () => {
    const { user } = await open("#/topic/ts1");
    await waitFor(() => expect(within(document.querySelector<HTMLElement>(".sidebar")!).getAllByText("recipes · Ana").length).toBeGreaterThan(0));
    await waitFor(() => expect(head().getByText("Shared by Ana")).toBeInTheDocument());
    expect(head().queryByText(/Collaborator|Viewer/)).toBeNull();
    await waitFor(() => expect(document.querySelector(".chat__column .bubble--origin")).toHaveTextContent("Ana"));
    expect(messageBox()).toBeInTheDocument();
    // Stopping, deleting, and renaming stay the sharer's.
    await user.click(head().getByRole("button", { name: "More" }));
    await screen.findByRole("menuitem", { name: "Interrupt" });
    expect(screen.queryByRole("menuitem", { name: "Stop agent" })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: /Delete/ })).toBeNull();
    expect(screen.queryByRole("menuitem", { name: "Rename" })).toBeNull();
    await user.keyboard("{Escape}");
    go("#/project/" + encodeURIComponent("recipes · Ana"));
    await user.click(await waitFor(() => within(screen.getByRole("main")).getByRole("button", { name: "New agent" })));
    await poll(launchedGroup, (group) => expect(group).toBe("g-peer-ana-recipes"));
  });

  test("an unreachable sharer's chats take no input and say why", async () => {
    await open("#/topic/ts1", ["/sharing/peer?name=ana&state=unreachable"]);
    await screen.findByText("Ana's Vendetta is not reachable. What shows is the last it sent.");
    expect(messageBox()).toBeNull();
    await mock("/sharing/peer?name=ana&state=linked");
    await waitFor(() => expect(messageBox()).toBeInTheDocument());
  });

  test("a shared chat's approvals stay the sharer's while its questions are answered here", async () => {
    await open("#/topic/ts2", ["/command-approval?topic=ts2", "/ask?topic=ts2"]);
    const chat = () => within(document.querySelector<HTMLElement>(".chat__column")!);
    const approval = () => chat().getByTestId("approval-card");
    const question = () => within(chat().getByRole("region", { name: "Question" }));
    await waitFor(() => expect(approval().querySelector(".approval-card__title")).toHaveTextContent(/^Deploy to staging$/));
    expect(within(approval()).queryAllByRole("button")).toHaveLength(0);
    await waitFor(() => expect(question().getByRole("radio", { name: /Staging/ })).toBeEnabled());
    expect(chat().getByRole("region", { name: "Question" }).querySelector(".question__actions button")).not.toBeNull();
    // While the sharer is out of reach, the question takes no answer from here either.
    await mock("/sharing/peer?name=ana&state=unreachable");
    await waitFor(() => expect(question().getByRole("radio", { name: /Staging/ })).toBeDisabled());
    expect(chat().getByRole("region", { name: "Question" }).querySelector(".question__actions")).toBeNull();
  });

  test("New agent and + on a shared project start at the sharer's, and are gone while they are out of reach", async () => {
    const { user } = await open("#/project/" + encodeURIComponent("recipes · Ana"));
    const sidebar = () => within(document.querySelector<HTMLElement>(".sidebar")!);
    const plus = () => sidebar().queryByRole("button", { name: "Start an agent in recipes · Ana" });
    const shortcut = () => within(screen.getByRole("main")).queryByRole("button", { name: "New agent" });
    await waitFor(() => expect(plus()).not.toBeNull());
    await waitFor(() => expect(shortcut()).not.toBeNull());
    await mock("/sharing/peer?name=ana&state=unreachable");
    await waitFor(() => expect(plus()).toBeNull());
    expect(shortcut()).toBeNull();
    const project = all(".sidebar .project").find((el) => el.textContent?.includes("recipes · Ana"))!;
    await user.click(within(project).getByRole("button", { name: "Actions for recipes · Ana" }));
    await screen.findAllByRole("menuitem");
    expect(screen.queryByRole("menuitem", { name: "New agent here" })).toBeNull();
    await user.keyboard("{Escape}");
    await mock("/sharing/peer?name=ana&state=linked");
    // Once it is back: a wait whose callback returns null instead of throwing ends at once.
    await waitFor(() => expect(plus()).not.toBeNull());
    await user.click(plus()!);
    await poll(launchedGroup, (group) => expect(group).toBe("g-peer-ana-recipes"));
  });

  test("a revoked share's chats go, with a toast", async () => {
    await open("#/topic/ts1");
    // The shares list is in once the chat offers Leave: what goes is told against it.
    await waitFor(() => expect(head().getByRole("button", { name: "Leave Ana’s project" })).toBeInTheDocument());
    await mock("/sharing/revoke?id=r-ana-recipes");
    await screen.findByText("Ana stopped sharing recipes with you.");
    await waitFor(rowGone("Meal plan"));
    expect(within(document.querySelector<HTMLElement>(".sidebar")!).queryAllByText("recipes · Ana")).toHaveLength(0);
  });

  test("leaving a received share removes it, with no toast that it was stopped", async () => {
    const { user } = await open("#/topic/ts1");
    const toasts = watchToasts();
    await user.click(await waitFor(() => head().getByRole("button", { name: "Leave Ana’s project" })));
    const ask = () => within(document.querySelector<HTMLElement>(".dialog--confirm")!);
    await waitFor(() => expect(ask().getByRole("heading", { name: "Leave recipes?" })).toBeInTheDocument());
    expect(ask().getByText("Its chats go from your devices. Ana can share it again.")).toBeInTheDocument();
    // Nothing goes until it is confirmed.
    expect(row("Meal plan")).toBeInTheDocument();
    await user.click(ask().getByRole("button", { name: "Leave" }));
    await waitFor(rowGone("Meal plan"));
    await screen.findByText("Left Ana’s recipes");
    // Until its toast goes, nothing says it was stopped.
    await waitFor(() => expect(screen.queryByText("Left Ana’s recipes")).toBeNull(), { timeout: 10_000 });
    toasts.stop();
    expect(toasts.seen.filter((t) => /stopped sharing/.test(t))).toEqual([]);
  });

  test("a revoked project is said once, by the app itself", async () => {
    await open("#/topic/ts1");
    const toasts = watchToasts();
    // The shares list is in once the chat offers Leave: what goes is told against it.
    await waitFor(() => expect(head().getByRole("button", { name: "Leave Ana’s project" })).toBeInTheDocument());
    await mock("/sharing/revoke?id=r-ana-recipes");
    await screen.findByText("Ana stopped sharing recipes with you.");
    // Until its toast goes, it is said once.
    await waitFor(() => expect(screen.queryByText("Ana stopped sharing recipes with you.")).toBeNull(), { timeout: 15_000 });
    toasts.stop();
    expect(toasts.seen.filter((t) => t.includes("stopped sharing"))).toEqual(["Ana stopped sharing recipes with you."]);
  });

  test("the overview shows a shared agent's card, which opens its chat", async () => {
    const { user } = await open("#/p/dashboard/overview");
    const agent = await waitFor(() => within(screen.getByRole("main", { name: "Overview" })).getAllByRole("group", { name: "Shopping list" })[0]);
    await user.click(agent.querySelector<HTMLElement>(".dash-card__title")!);
    await waitFor(() => expect(location.hash).toMatch(/#\/topic\//));
  });
});

describe("sharing lists", () => {
  const sharing = () => within(screen.getByRole("region", { name: "Sharing" }));
  const grow = (text: string) => all(".q-grow", screen.getByRole("region", { name: "Sharing" })).find((el) => el.textContent?.includes(text))!;
  const sets = (sent: Record<string, any>[]) => sent.filter((f) => f.action === "set").map((f) => f.args);

  test("a switch shares at once with sharing set; Everyone's shows on everywhere and says so", async () => {
    const sent = sentFrames(["sharing"]);
    const { user } = await open("#/people/ana");
    const claude = () => sharing().getByRole("switch", { name: "Claude" });
    await user.click(await waitFor(() => claude()));
    await waitFor(() => expect(claude()).not.toBeChecked());
    expect(sets(sent)[0]).toEqual({ to: "person:ana", what: "claude@own", on: false });
    await waitFor(() => expect(within(screen.getByRole("navigation", { name: "People" })).getByRole("button", { name: /^Ana/ })).toHaveTextContent("Git · Voice · humanizer · 3 more"));
    // On for everyone: Boris's Claude stays on, dimmed, and is turned off where it was set.
    go("#/people/everyone");
    await screen.findByRole("article", { name: "Everyone" });
    await user.click(await waitFor(() => sharing().getByRole("switch", { name: "Voice" })));
    await waitFor(() => expect(sharing().getByRole("switch", { name: "Voice" })).toBeChecked());
    go("#/people/boris");
    await screen.findByRole("article", { name: "Boris" });
    await waitFor(() => expect(sharing().getByRole("switch", { name: "Voice" })).toBeChecked());
    await user.click(sharing().getByRole("switch", { name: "Voice" }));
    await waitFor(() => expect(within(grow("Voice")).getByText(/From Everyone/)).toBeInTheDocument());
    await waitFor(() => expect(sharing().getByRole("switch", { name: "Voice" })).toBeDisabled());
  });

  test("Claude on a person whose project runs applies when it restarts", async () => {
    const { user } = await open("#/people/boris");
    const claude = () => sharing().getByRole("switch", { name: "Claude" });
    const before = (await waitFor(() => claude())).getAttribute("aria-checked");
    await user.click(claude());
    await waitFor(() => expect(claude().getAttribute("aria-checked")).not.toBe(before));
    await waitFor(() => expect(claude()).toBeEnabled());
    await user.click(claude());
    await waitFor(() => expect(grow("Claude")).toHaveTextContent("Applies when shop restarts"));
  });

  test("the skills picker: search, tick, Everyone's ticked and marked, a refusal and a clash said", async () => {
    const sent = sentFrames(["sharing"]);
    const { user } = await open("#/people/ana");
    await user.click(await waitFor(() => sharing().getByRole("button", { name: /^Skills/ })));
    await waitFor(() => expect(dialog().getByRole("heading", { name: "Skills for Ana" })).toBeInTheDocument());
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "humanizer" })).toBeChecked());
    const plans = dialog().getByRole("checkbox", { name: "writing-plans" });
    expect(plans).toBeChecked();
    expect(plans).toBeDisabled();
    const plansRow = all(".picker-row", dialogEl()).find((el) => el.textContent?.includes("writing-plans"))!;
    expect(within(plansRow).getByText("Everyone")).toBeInTheDocument();
    expect(dialog().getByRole("checkbox", { name: "proton-pass" })).toBeDisabled();
    expect(dialog().getByText(/proton-pass\/session\.key is named like a credential or a database/)).toBeInTheDocument();
    expect(dialog().getByText(/Ana has one of the same name; it wins/)).toBeInTheDocument();
    await user.type(dialog().getByLabelText("Search skills"), "refero");
    await waitFor(() => expect(all(".picker-row", dialogEl())).toHaveLength(1));
    await user.click(dialog().getByText("refero-design"));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "refero-design" })).toBeChecked());
    expect(sets(sent)[0]).toEqual({ to: "person:ana", what: "skill:refero-design", on: true });
    await user.click(dialog().getByRole("button", { name: "Done" }));
    await waitFor(() => expect(sharing().getByRole("button", { name: "Skills: 3" })).toBeInTheDocument());
  });

  test("Check all and Uncheck all act only on the searched skills that can change here", async () => {
    const sent = sentFrames(["sharing"]);
    const { user } = await open("#/people/ana");
    await user.click(await waitFor(() => sharing().getByRole("button", { name: /^Skills/ })));
    const search = await waitFor(() => dialog().getByLabelText("Search skills"));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "humanizer" })).toBeInTheDocument());
    await user.type(search, "refero");
    await waitFor(() => expect(all(".picker-row", dialogEl())).toHaveLength(1));
    await user.click(dialog().getByRole("button", { name: "Check all" }));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "refero-design" })).toBeChecked());
    expect(sets(sent)).toEqual([{ to: "person:ana", what: "skill:refero-design", on: true }]);
    await user.clear(dialog().getByLabelText("Search skills"));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "humanizer" })).toBeInTheDocument());
    await waitFor(() => expect(dialog().getByRole("button", { name: "Uncheck all" })).toBeEnabled());
    await user.click(dialog().getByRole("button", { name: "Uncheck all" }));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "humanizer" })).not.toBeChecked());
    expect(dialog().getByRole("checkbox", { name: "writing-plans" })).toBeChecked();
    expect(sets(sent).filter((a) => !a.on).map((a) => a.what).sort()).toEqual(["skill:humanizer", "skill:refero-design"]);
  });

  test("a refused share says why and stays off", async () => {
    const { user } = await open("#/people/cleo");
    await user.click(await waitFor(() => sharing().getByRole("button", { name: /^MCP servers/ })));
    await user.click(await waitFor(() => dialog().getByText("brave")));
    await waitFor(() => expect(screen.getAllByText(/sharing_busy/).length).toBeGreaterThan(0));
    expect(dialog().getByRole("checkbox", { name: "brave" })).not.toBeChecked();
  });

  test("the passwords picker: whole vaults, the single items shared, and a search for one more", async () => {
    const { user } = await open("#/people/ana");
    await user.click(await waitFor(() => sharing().getByRole("button", { name: /^Passwords/ })));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "Team" })).toBeChecked());
    expect(dialog().getByRole("checkbox", { name: "Personal" })).not.toBeChecked();
    expect(all(".picker-row", dialogEl()).find((el) => el.textContent?.includes("Personal"))).toHaveTextContent("208 items");
    expect(dialog().getByRole("checkbox", { name: "GitHub PAT" })).toBeChecked();
    expect(dialog().getByText(/Agents ask when they need one; Ana approves each read\./)).toBeInTheDocument();
    await user.type(dialog().getByLabelText("Search items"), "npm");
    await user.click(await waitFor(() => dialog().getByText("npm token")));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "npm token" })).toBeChecked());
    await user.clear(dialog().getByLabelText("Search items"));
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "npm token" })).toBeChecked());
  });
});

describe("project sharing", () => {
  test("my project: who has it with Stop sharing, Share with someone, and its own Sharing list", async () => {
    const { user } = await open("#/people/ana");
    await user.click(await waitFor(() => within(document.querySelector<HTMLElement>(".person-projects")!).getByRole("button", { name: /vendetta/ })));
    await waitFor(() => expect(location.hash).toMatch(/#\/project\/vendetta\/sharing$/));
    const articleEl = () => screen.getByRole("article", { name: "vendetta sharing" });
    const art = () => within(articleEl());
    await waitFor(() => expect(art().getByText(/Claude and Git are your own login\./)).toBeInTheDocument());
    // Claude and Git are mine; Codex and Antigravity are grants of their own (#341).
    expect(art().getAllByRole("switch")).toHaveLength(2);
    expect(art().getByRole("switch", { name: "Codex" })).not.toBeChecked();
    expect(art().getByRole("switch", { name: "Antigravity" })).not.toBeChecked();
    expect(art().getByRole("button", { name: "MCP servers: 1" })).toHaveTextContent("gateway");
    expect(art().getByRole("button", { name: "Skills: 1" })).toHaveTextContent("1 from Everyone");
    await user.click(art().getByRole("button", { name: "Share with someone" }));
    await user.click(await waitFor(() => dialog().getByRole("button", { name: /Boris/ })));
    await screen.findByText("Shared vendetta with Boris");
    const grow = (name: string) => all(".q-grow", articleEl()).find((el) => el.textContent?.includes(name));
    await waitFor(() => expect(grow("Boris")).toBeDefined());
    await user.click(within(grow("Ana")!).getByRole("button", { name: "Stop sharing" }));
    await user.click(await waitFor(() => within(document.querySelector<HTMLElement>(".dialog--confirm")!).getByRole("button", { name: "Remove" })));
    await waitFor(() => expect(grow("Ana")).toBeUndefined());
  });

  test("their project: what comes from them dimmed, extras for it alone, and Leave", async () => {
    const { user } = await open("#/people/ana/pinebox");
    const articleEl = await screen.findByRole("article", { name: "pinebox sharing" });
    const art = () => within(screen.getByRole("article", { name: "pinebox sharing" }));
    await waitFor(() => expect(all(".people-chips .q-chip.is-dim", articleEl).map((el) => el.textContent?.trim())).toEqual(["Git", "humanizer", "writing-plans", "Team", "GitHub PAT"]));
    expect(art().getByRole("button", { name: "MCP servers: 1" })).toHaveTextContent("gateway");
    await user.click(art().getByRole("button", { name: "Add Codex, Antigravity, Skills, or Passwords" }));
    await user.click(await waitFor(() => dialog().getByRole("button", { name: "Passwords" })));
    await waitFor(() => expect(dialog().getByRole("heading", { name: "Passwords for pinebox" })).toBeInTheDocument());
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "Team" })).toBeDisabled());
    await user.click(all(".picker-row", dialogEl()).find((el) => el.textContent?.includes("31 items"))!);
    await waitFor(() => expect(dialog().getByRole("checkbox", { name: "Agents" })).toBeChecked());
    await user.click(dialog().getByRole("button", { name: "Done" }));
    await waitFor(() => expect(art().getByRole("button", { name: "Passwords: 1" })).toHaveTextContent("Agents"));
    await user.click(art().getByRole("button", { name: "Leave pinebox" }));
    await user.click(await waitFor(() => within(document.querySelector<HTMLElement>(".dialog--confirm")!).getByRole("button", { name: "Leave" })));
    await waitFor(() => expect(screen.queryByRole("button", { name: "Leave pinebox" })).toBeNull());
  });

  test("sharing a project from a person: a host project moves into a sandbox first", async () => {
    const { user } = await open("#/people/boris");
    await user.click(await screen.findByRole("button", { name: "Share a project with Boris" }));
    await waitFor(() => expect(dialog().getByRole("button", { name: /xdealer/ })).toHaveTextContent("Only you"));
    await user.click(dialog().getByRole("button", { name: /dotfiles/ }));
    await waitFor(() => expect(dialog().getByRole("heading", { name: "Run dotfiles in a sandbox" })).toBeInTheDocument());
  });
});
