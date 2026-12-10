// The web client against the mock endpoint: the projects view. Audio files and a video's cue
// marks need a browser's media: e2e/projects-view.spec.ts.
import { expect, test } from "vitest";
import { all, launched, mock, openApp, poll, projectGroup, recordId, reloadApp, screen, waitFor, within } from "../test/app";

const counts = (scope: Element) => scope.querySelector(".state-counts");
const sidebar = () => document.querySelector<HTMLElement>(".sidebar")!;
const names = () => all(".sidebar .project-row .row__title").map((el) => el.textContent);
const projectRow = (name: string) => {
  const found = all(".sidebar .project-row").find((el) => el.querySelector(".row__title")?.textContent === name);
  if (!found) throw new Error(`no project row ${name}`);
  return found;
};
const groupEl = (name: string) => within(sidebar()).getByRole("region", { name });
const layout = () => within(screen.getByRole("radiogroup", { name: "Layout" }));
const newChat = () => within(screen.getByRole("dialog", { name: "New chat" }));
const projectsPrefs = { chatsLayout: JSON.stringify("projects") };

test("counts each project's agents by state beside its name in the tree, and starts an agent there from its +", async () => {
  const { user } = await openApp();
  // What needs the owner first; exited chats and history's exited conversations after.
  await waitFor(() => expect(counts(groupEl("vendetta").querySelector(".project")!)).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited"));
  expect(counts(groupEl("vendetta").querySelector(".project")!)!.querySelectorAll(".state-dot")).toHaveLength(5);
  // Changelog sweep, whose manager runs in docs-site, counts here too.
  expect(counts(groupEl("acme-art.shop").querySelector(".project")!)).toHaveAttribute("aria-label", "3 ready, 1 exited");
  await user.click(projectGroup("vendetta").getByRole("button", { name: "Start an agent in vendetta" }));
  // That project, already chosen.
  await waitFor(() => expect(newChat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: vendetta"));
  // An agent or a manager, as from the main button.
  expect(newChat().getByRole("button", { name: "Type: Agent" })).toBeInTheDocument();
  await user.type(newChat().getByRole("textbox", { name: "First message" }), "Tidy the README");
  await user.click(newChat().getByRole("button", { name: "Start in vendetta" }));
  await poll(launched, (l) => expect(l.map((x) => x.project_id)).toEqual([recordId("vendetta")]));
});

test("lists projects with their agents by state, remembered, and opens one to its agents and back", async () => {
  const { user } = await openApp();
  await waitFor(() => expect(layout().getByRole("radio", { name: "Tree" })).toHaveAttribute("aria-checked", "true"));
  await user.click(layout().getByRole("radio", { name: "Projects" }));
  // Chats, then the tree's order, then projects only history knows, then those only a vendetta.toml names.
  const every = ["Chats", "vendetta", "peak-coach", "groceries", "acme-art.shop", "garden", "docs-site", "billing", "recipes", "shop", "api"];
  await waitFor(() => expect(names()).toEqual(every), { timeout: 20_000 });
  expect(counts(projectRow("vendetta"))).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited");
  // Only exited conversations: a chat, or history alone.
  expect(counts(projectRow("garden"))).toHaveAttribute("aria-label", "1 exited");
  expect(counts(projectRow("recipes"))).toHaveAttribute("aria-label", "1 exited");
  // A manager's members count with it, as the tree lists them, at every level.
  expect(counts(projectRow("docs-site"))).toHaveAttribute("aria-label", "1 running, 2 team working, 1 ready, 1 unknown");
  // Unread messages stay visible on the project.
  expect(projectRow("vendetta").querySelector(".unread-badge, .badge")).not.toBeNull();
  expect(all(".sidebar .row--member")).toHaveLength(0);
  // This device remembers the view.
  await reloadApp();
  await waitFor(() => expect(layout().getByRole("radio", { name: "Projects" })).toHaveAttribute("aria-checked", "true"));
  // Projects only history knows come, in their places, once history loads again.
  await waitFor(() => expect(names()).toEqual(every), { timeout: 20_000 });
  // A search finds projects by name, any case, anywhere in it.
  const search = () => screen.getByRole("searchbox", { name: "Search projects" });
  await user.type(search(), "SHOP");
  await waitFor(() => expect(names()).toEqual(["acme-art.shop", "shop"]));
  await user.clear(search());
  await waitFor(() => expect(names()).toEqual(every));
  // Entered: its agents as the tree lists them, live first, then exited.
  await user.click(projectRow("vendetta").querySelector<HTMLElement>(".row__link")!);
  const titles = () => all(".row__title", groupEl("vendetta")).map((el) => el.textContent);
  await waitFor(() => expect(titles()).toEqual(["Release notes", "Fix the HUD resize", "Resumed audit", "Web client parity", "Health check", "Flaky test triage"]));
  expect(all(".row--member", groupEl("vendetta"))).toHaveLength(2);
  expect(all(".row--member .team-tag", groupEl("vendetta"))).toHaveLength(0);
  expect(all(".list__label", groupEl("vendetta")).map((el) => el.textContent)).toEqual(["Exited"]);
  expect(groupEl("vendetta").querySelector(".project__toggle .state-counts")).toHaveAttribute("aria-label", "1 approval required, 1 question waiting, 1 running, 1 starting, 2 exited");
  // A search inside filters its agents: a member without its manager wears its tag.
  const inside = () => screen.getByRole("searchbox", { name: "Search agents in the project" });
  await user.type(inside(), "parity");
  await waitFor(() => expect(titles()).toEqual(["Web client parity"]));
  expect(all(".row", groupEl("vendetta")).find((el) => el.textContent?.includes("Web client parity"))!.querySelector(".team-tag--member")).toHaveTextContent("Fix the HUD resize");
  await user.clear(inside());
  // Opening an agent keeps the project open; reloading too.
  await waitFor(() => expect(titles()[0]).toBe("Release notes"));
  const release = all(".row", groupEl("vendetta")).find((el) => el.querySelector(".row__title")?.textContent === "Release notes")!;
  await user.click(release.querySelector<HTMLElement>(".row__link")!);
  await screen.findByRole("main", { name: "Release notes" });
  await reloadApp();
  await waitFor(() => expect(titles()[0]).toBe("Release notes"));
  // Back to the projects.
  await user.click(screen.getByRole("button", { name: "Back to projects" }));
  await waitFor(() => expect(names()[1]).toBe("vendetta"));
  // A + on a project starts an agent there.
  await user.click(within(projectRow("docs-site")).getByRole("button", { name: "Start an agent in docs-site" }));
  await waitFor(() => expect(newChat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: docs-site"));
  // A manager starts there too, the project already chosen.
  await user.click(newChat().getByRole("button", { name: "Type: Agent" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /^Manager/ }));
  await user.type(await waitFor(() => newChat().getByRole("textbox", { name: "Request" })), "Ship the docs");
  await waitFor(() => expect(newChat().getByRole("button", { name: "Start in docs-site" })).toBeEnabled());
  await user.click(newChat().getByRole("button", { name: "Cancel" }));
  // The tree, as before.
  await user.click(layout().getByRole("radio", { name: "Tree" }));
  await waitFor(() => expect(all(".row--member", groupEl("vendetta"))).toHaveLength(2));
}, 60_000);

test("counts only chats that are not muted in a project's unread total, a muted chat's own count drawn quiet", async () => {
  const { user } = await openApp("#/", { prefs: projectsPrefs });
  // Docs lead's one reply; its muted member's three stay on its own row.
  await waitFor(() => expect(projectRow("docs-site").querySelector(".badge")).toHaveTextContent(/^1$/));
  await user.click(projectRow("docs-site").querySelector<HTMLElement>(".row__link")!);
  const rowTitled = (title: string) => all(".sidebar .row").find((el) => el.querySelector(".row__title")?.textContent === title);
  await waitFor(() => expect(rowTitled("Changelog sweep")?.querySelector(".badge")).toHaveTextContent(/^3$/));
  const badge = rowTitled("Changelog sweep")!.querySelector(".badge")!;
  expect(badge).toHaveClass("is-muted");
  expect(badge).toHaveAccessibleName("3 unread, muted");
  expect(rowTitled("Docs lead")!.querySelector(".badge")).not.toHaveClass("is-muted");
  // The page title counts none of the muted chats either.
  const title = Number(/^\((\d+)\)/.exec(document.title)?.[1] ?? 0);
  expect(title).toBeGreaterThan(0);
  await user.click(screen.getByRole("button", { name: "Back to projects" }));
  await waitFor(() => expect(all(".sidebar .project-row").length).toBeGreaterThan(0));
  const rows = all(".sidebar .project-row .badge").map((el) => Number(el.textContent));
  const masterBadge = document.querySelector(".sidebar .row--master .badge");
  const master = masterBadge ? Number(masterBadge.textContent) : 0;
  expect(rows.reduce((sum, n) => sum + n, 0) + master).toBe(title);
});

test("a project needing the owner says so on its row, and an emptied project goes back to the list", async () => {
  const { user } = await openApp("#/", { prefs: { ...projectsPrefs, chatsProject: JSON.stringify("peak-coach") } });
  await waitFor(() => expect(groupEl("peak-coach").querySelector(".row__title")).toHaveTextContent(/^Training coach$/));
  await mock("/ask?topic=t7&question=release");
  await user.click(screen.getByRole("button", { name: "Back to projects" }));
  await waitFor(() => expect(projectRow("peak-coach")).toHaveClass("needs-you"));
  await waitFor(() => expect(counts(projectRow("peak-coach"))).toHaveAttribute("aria-label", "1 question waiting, 1 exited"));
  // A remembered project that is gone shows the projects.
  await openApp("#/", { prefs: { ...projectsPrefs, chatsProject: JSON.stringify("nowhere") } });
  await waitFor(() => expect(all(".sidebar .project-row").length).toBeGreaterThan(0));
});

test("a project whose chats are all gone stays, opens to New agent, and starts one there", async () => {
  const { user } = await openApp("#/", { prefs: projectsPrefs });
  await waitFor(() => projectRow("vendetta"));
  // Its only agent auto-deleted, its group stays, and its session still opens agents there.
  await mock("/group?name=homelab");
  await waitFor(() => expect(counts(projectRow("homelab"))).toHaveAttribute("aria-label", "No agents"));
  await user.click(projectRow("homelab").querySelector<HTMLElement>(".row__link")!);
  await waitFor(() => expect(within(groupEl("homelab")).getByText("No agents here")).toBeInTheDocument());
  await user.click(within(groupEl("homelab")).getByRole("button", { name: "Start an agent in homelab" }));
  await waitFor(() => expect(newChat().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: homelab"));
  await user.type(newChat().getByRole("textbox", { name: "First message" }), "Renew the certificates");
  await user.click(newChat().getByRole("button", { name: "Start in homelab" }));
  await poll(launched, (l) => expect(l.map((x) => x.project_id)).toEqual([recordId("homelab")]));
  // The tree lists it too, beneath the projects with agents.
  await user.click(layout().getByRole("radio", { name: "Tree" }));
  await waitFor(() => expect(groupEl("homelab")).toBeInTheDocument());
});

test("New agent from a project Vendetta knows no folder for picks none, never another project", async () => {
  const { user } = await openApp("#/", { prefs: projectsPrefs });
  await waitFor(() => projectRow("vendetta"));
  await mock("/group?name=aquarium");
  await user.click(await waitFor(() => projectRow("aquarium").querySelector<HTMLElement>(".row__link")!));
  await user.click(await waitFor(() => within(groupEl("aquarium")).getByRole("button", { name: "Start an agent in aquarium" })));
  // Once the projects are listed, none is chosen.
  const picker = () => newChat().getByRole("button", { name: /^Project: / });
  await waitFor(() => expect(picker()).toHaveTextContent(/^Choose a project$/));
  expect(picker()).toHaveAccessibleName("Project: none");
  await user.type(newChat().getByRole("textbox", { name: "First message" }), "Feed the fish");
  expect(newChat().getByRole("button", { name: "Send" })).toBeDisabled();
});
