// The web client against the mock endpoint: managers and their teams.
// Whether a row's or header's name fits beside its tag, how tags look, and where a press on a
// member tag lands are layout: e2e/teams.spec.ts.
import { expect, test } from "vitest";
import { all, go, launched, mock, openApp, poll, recordId, reloadApp, screen, waitFor, within, type Opened } from "../test/app";

type User = Opened["user"];

const sidebar = () => document.querySelector<HTMLElement>(".sidebar")!;
/** The sidebar's group of a project, by its exact name. */
const group = (name: string) => within(sidebar()).getByRole("region", { name });
/** A scope's rows with this exact title. */
const titled = (scope: ParentNode, title: string) => all(".row", scope).filter((r) => r.querySelector(".row__title")?.textContent === title);
/** The sidebar's first row with this exact title. */
const byTitle = (title: string) => {
  const found = titled(sidebar(), title)[0];
  if (!found) throw new Error(`no row ${title}`);
  return found;
};
/** Opens the chat of the sidebar's row with this exact title. */
async function openTitled(user: User, title: string) {
  await user.click(await waitFor(() => byTitle(title).querySelector<HTMLElement>(".row__link") ?? byTitle(title)));
}
const one = (scope: ParentNode, title: string) => {
  const found = titled(scope, title);
  if (found.length !== 1) throw new Error(`${found.length} rows ${title}`);
  return found[0];
};
/** The sidebar's rows that mention `text`, as the e2e `row` matches. */
const mentioning = (text: string) => all(".sidebar .row").filter((r) => r.textContent?.includes(text));
const toast = () => document.querySelector(".toast");
const bar = () => screen.queryByRole("toolbar", { name: "Selected agents" });
const main = (name: string) => within(screen.getByRole("main", { name }));
const rightClick = (user: User, target: Element) => user.pointer({ keys: "[MouseRight]", target });
const managerTag = (el: Element) => el.querySelector(".team-tag--manager");

/** Opens the search from the chat list's box and types into it. */
async function searchFor(user: User, text: string) {
  await user.click(screen.getByLabelText("Search chats"));
  const box = within(await screen.findByRole("dialog", { name: "Search" })).getByRole("combobox");
  await user.clear(box);
  await user.type(box, text);
}

/** The chats the search found with this exact title. */
const found = (title: string) =>
  within(screen.getByRole("dialog", { name: "Search" }))
    .queryAllByRole("option")
    .filter((o) => o.querySelector(".switcher__title")?.textContent === title);

async function selectAgents(user: User) {
  await user.click(screen.getByRole("button", { name: "Select agents" }));
  await waitFor(() => expect(bar()).not.toBeNull());
}
const check = (user: User, name: string) => user.click(screen.getByRole("checkbox", { name: `Select ${name}` }));
const barButton = (name: string) => within(bar()!).getByRole("button", { name });

/** An agent in the Add to Manager dialog by its exact title, not by a member tag naming it. */
const addDialog = () => screen.getByRole("dialog", { name: "Add to Manager" });
const choice = (title: string) => all(".project-option", addDialog()).filter((o) => o.querySelector(".project-option__title")?.textContent === title);

async function openProjectPage(user: User, name: string) {
  await user.click(all(".project__toggle").find((el) => el.textContent?.includes(name))!);
  return within(await screen.findByRole("main", { name }));
}

const memberRows = (scope: ParentNode) => all(".row--member", scope);

test("nests a manager's team beneath it, marks the manager, and never the Master", async () => {
  const { user } = await openApp();
  const manager = () => byTitle("Fix the HUD resize");
  await waitFor(() => expect(managerTag(manager())).not.toBeNull());
  expect(manager()).not.toHaveClass("row--member");
  expect(byTitle("Release notes")).not.toHaveClass("row--member");
  expect(managerTag(manager())).toHaveTextContent(/^Manager$/);
  expect(managerTag(manager())).toHaveAttribute("title", "Manager of 2 agents");
  expect(mentioning("Master").every((r) => !r.querySelector(".team-tag"))).toBe(true);
  // Its members come right beneath it, one level in.
  const listed = all(".row", group("vendetta")).map((r) => ({ title: r.querySelector(".row__title")?.textContent, member: r.classList.contains("row--member") }));
  const at = listed.findIndex((r) => r.title === "Fix the HUD resize");
  expect(listed.slice(at + 1, at + 3).map((r) => r.title).sort()).toEqual(["Resumed audit", "Web client parity"]);
  expect(listed.slice(at + 1, at + 3).every((r) => r.member)).toBe(true);
  // The project's own page nests them the same way.
  const page = await openProjectPage(user, "vendetta");
  const agents = () => page.getByRole("region", { name: "Agents" });
  await waitFor(() => expect(memberRows(agents())).toHaveLength(2));
  expect(managerTag(all(".row", agents()).find((r) => r.textContent?.includes("Fix the HUD resize"))!)).not.toBeNull();
});

test("New agent in team starts one in the manager's project and team, beneath it from its first frame", async () => {
  const { user } = await openApp();
  await openTitled(user, "Fix the HUD resize");
  await user.click(await waitFor(() => main("Fix the HUD resize").getByRole("button", { name: "More" })));
  await user.click(await screen.findByRole("menuitem", { name: "New agent in team…" }));
  const chat = within(await screen.findByRole("dialog", { name: "New chat" }));
  expect(chat.getByTestId("new-chat-in-team")).toHaveTextContent(/^Joins Fix the HUD resize’s team$/);
  // Sent to its manager's team, never to the Master.
  expect(chat.queryByRole("button", { name: "To Master" })).toBeNull();
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Check the HUD on a second monitor");
  await user.click(await chat.findByRole("button", { name: "Start in vendetta" }));
  await poll(async () => (await launched()).at(-1), (last) => expect(last).toMatchObject({ in_team: "t2", prompt: "Check the HUD on a second monitor" }));
  // Beneath its manager, muted, never at the top level first.
  const created = () => all(".row", group("vendetta")).filter((r) => /^New /.test(r.querySelector(".row__title")?.textContent ?? ""));
  await waitFor(() => expect(created()).toHaveLength(1));
  expect(created()[0]).toHaveClass("row--member");
});

test("tags managers wherever their names show, and members wherever they are not beneath their manager", async () => {
  const { user } = await openApp();
  await waitFor(() => expect(managerTag(byTitle("Docs lead"))).toHaveTextContent(/^Manager$/));
  // Beneath its manager, from another project, a member wears no member tag, only its own project.
  const docsSweep = one(group("docs-site"), "Changelog sweep");
  expect(docsSweep).toHaveClass("row--member");
  expect(docsSweep.querySelector(".team-tag--member")).toBeNull();
  expect(docsSweep.querySelector(".elsewhere-tag")).toHaveTextContent(/^acme-art\.shop$/);
  expect(all(".sidebar .row--member .team-tag--member")).toHaveLength(0);
  // In its own project it heads its own row, managed by its manager elsewhere.
  expect(one(group("acme-art.shop"), "Changelog sweep").querySelector(".managed-by")).toHaveTextContent(/^Managed by Docs lead$/);
  // The search lists it once, with its manager's name.
  await searchFor(user, "sweep");
  await waitFor(() => expect(found("Changelog sweep")).toHaveLength(1));
  expect(found("Changelog sweep")[0].querySelector(".team-tag--member")).toHaveTextContent("Docs lead");
  await user.keyboard("{Escape}");
  // History lists every agent away from its manager.
  await user.click(screen.getByRole("radio", { name: "History" }));
  const hist = (title: string) => all(".sidebar .row--history").find((r) => r.querySelector(".row__title")?.textContent === title)!;
  await waitFor(() => expect(managerTag(hist("Fix the HUD resize"))).toHaveTextContent(/^Manager$/));
  // A member's manager goes on the metadata line, so its own name keeps the first.
  const parity = hist("Web client parity");
  expect(parity.querySelector(".row__subtitle .team-tag--member")).toHaveTextContent("Fix the HUD resize");
  expect(parity.querySelector(".row__top .team-tag")).toBeNull();
  expect(parity.querySelector(".row__subtitle")!.textContent).toBe("vendettaFix the HUD resizeManaged by Fix the HUD resize");
  // Its provider is an icon, named for assistive technology.
  expect(within(parity.querySelector<HTMLElement>(".row__subtitle")!).getByRole("img", { name: "Claude" })).toBeInTheDocument();
  // Its harness's own logo, not the generic icon.
  // (The browser shows one of its light and dark logos: count the light one.)
  await waitFor(() => expect(all(".row__subtitle [data-provider=claude] img:not(.is-dark)", hist("Web client parity"))).toHaveLength(1));
  expect(hist("Changelog sweep").querySelector(".row__subtitle .team-tag--member")).toHaveTextContent("Docs lead");
  // A manager's tag leads its second line, so the name keeps the first.
  expect(hist("Fix the HUD resize").querySelector(".row__subtitle .team-tag--manager")).toHaveTextContent(/^Manager$/);
  expect(hist("Fix the HUD resize").querySelector(".row__top .team-tag")).toBeNull();
  expect(hist("Release notes").querySelector(".team-tag")).toBeNull();
  // A member's chat header names its manager, and opens its chat.
  go("#/topic/t1");
  const header = () => within(screen.getByRole("main", { name: "Web client parity" }).querySelector<HTMLElement>(".chat__head")!);
  const managedBy = await waitFor(() => header().getByRole("button", { name: "Managed by Fix the HUD resize" }));
  expect(header().queryAllByText("Manager", { exact: true })).toHaveLength(0);
  expect(screen.getByRole("main", { name: "Web client parity" }).querySelector(".chat__head .team-tag--manager")).toBeNull();
  await user.click(managedBy);
  await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t2$/));
  await waitFor(() => expect(screen.getByRole("main", { name: "Fix the HUD resize" }).querySelector(".chat__head .team-tag--manager")).toHaveTextContent(/^Manager$/));
  // The overview's cards say so too: how many a manager manages, and a member's first manager.
  await user.click(screen.getByRole("button", { name: "Overview" }));
  const overview = () => within(screen.getByRole("main", { name: "Overview" }));
  const card = (name: string) => overview().getByRole("group", { name });
  await waitFor(() => expect(card("Fix the HUD resize").querySelector(".dash-team")).toHaveTextContent(/^Manages 2$/));
  expect(card("Web client parity").querySelector(".dash-team")).toHaveTextContent(/^↳ Fix the HUD resize$/);
  expect(card("Checkout copy").querySelector(".dash-team")).toBeNull();
});

test("a member's tag clips a long manager name, and none shows once its manager is gone", async () => {
  await openApp("#/topic/t12");
  const header = () => screen.getByRole("main", { name: "Changelog sweep" }).querySelector(".chat__head")!;
  await waitFor(() => expect(header().querySelector(".team-tag--member")).toHaveTextContent("Docs lead"));
  await mock(`/retitle?topic=t11&title=${encodeURIComponent("Review team agents and await requests")}`);
  await waitFor(() => expect(header().querySelector(".team-tag--member")).toHaveTextContent("Review team agent…"));
  await mock("/forget?topic=t11");
  await waitFor(() => expect(header().querySelector(".team-tag")).toBeNull());
});

test("folds a manager's team beneath it, says what it hides, remembers it, and a search still finds its members", async () => {
  let { user } = await openApp();
  const manager = () => byTitle("Fix the HUD resize");
  const fold = () => within(manager()).getByRole("button", { name: "Hide Fix the HUD resize’s team" });
  const unfold = () => within(manager()).getByRole("button", { name: "Show Fix the HUD resize’s team" });
  const folded = () => manager().querySelector(".row__folded");
  const parityGone = () => expect(mentioning("Web client parity")).toHaveLength(0);
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "true"));
  // Only a manager with members beneath it folds.
  expect(all(".row__fold", group("vendetta"))).toHaveLength(1);
  await user.click(fold());
  await waitFor(() => expect(unfold()).toHaveAttribute("aria-expanded", "false"));
  expect(memberRows(group("vendetta"))).toHaveLength(0);
  parityGone();
  expect(folded()).toHaveTextContent(/^2 hidden$/);
  expect(folded()!.querySelector(".state-dot")).toBeNull();
  // A hidden member asking shows on its manager.
  await mock("/ask?topic=t1&question=release");
  await waitFor(() => expect(within(folded() as HTMLElement).getByRole("img", { name: "Question waiting" })).toBeInTheDocument());
  expect(folded()).toHaveAttribute("title", "2 members hidden, 1 needs you");
  // This device remembers it.
  ({ user } = await reloadApp());
  await waitFor(() => expect(folded()).toHaveTextContent(/^2 hidden$/));
  parityGone();
  expect(localStorage.getItem("vendetta.foldedTeams")).toBe(JSON.stringify(["t2"]));
  // The search finds hidden members anyway, and the list keeps them hidden.
  await searchFor(user, "parity");
  await waitFor(() => expect(found("Web client parity")).toHaveLength(1));
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
  parityGone();
  // Alt+Down steps over the hidden members.
  await openTitled(user, "Fix the HUD resize");
  await screen.findByRole("main", { name: "Fix the HUD resize" });
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t7$/));
  // From the keyboard.
  unfold().focus();
  expect(unfold()).toHaveFocus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "true"));
  expect(memberRows(group("vendetta"))).toHaveLength(2);
  expect(folded()).toBeNull();
  await reloadApp();
  await waitFor(() => expect(memberRows(group("vendetta"))).toHaveLength(2));
});

/** The rows of a project in the chat list: title and depth. */
const listedRows = (project: string) =>
  all(".row", group(project)).map((r) => ({ title: r.querySelector(".row__title")?.textContent ?? "", depth: Number(r.dataset.depth ?? 0) }));

test("nests a sub-manager's team beneath it, three levels deep, in the chat list and the project's page", async () => {
  const { user } = await openApp();
  const docs = () => group("docs-site");
  await waitFor(() => expect(titled(docs(), "Docs lead")).toHaveLength(1));
  const titles = listedRows("docs-site").map((r) => `${"  ".repeat(r.depth)}${r.title}`);
  // Docs lead manages API reference lead and Changelog sweep; API reference lead manages two of its own.
  const lead = titles.indexOf("Docs lead");
  expect(titles.slice(lead, lead + 5)).toEqual(["Docs lead", "  API reference lead", "    Endpoint examples", "    Error codes table", "  Changelog sweep"]);
  // The sub-manager wears Manager and folds; nested beneath its manager, no member tag.
  const sub = one(docs(), "API reference lead");
  expect(managerTag(sub)).toHaveAttribute("title", "Manager of 2 agents");
  expect(sub.querySelector(".team-tag--member")).toBeNull();
  expect(within(sub).getByRole("button", { name: "Hide API reference lead’s team" })).toBeInTheDocument();
  expect(managerTag(byTitle("Docs lead"))).toHaveAttribute("title", "Manager of 2 agents");
  // The search tags a member with its direct manager.
  await searchFor(user, "error codes");
  await waitFor(() => expect(found("Error codes table")[0]?.querySelector(".team-tag--member")).toHaveTextContent("API reference lead"));
  // The sub-manager wears both tags.
  const box = within(screen.getByRole("dialog", { name: "Search" })).getByRole("combobox");
  await user.clear(box);
  await user.type(box, "API reference");
  await waitFor(() => expect(found("API reference lead")[0]?.querySelector(".team-tag--manager")).toHaveTextContent(/^Manager$/));
  expect(found("API reference lead")[0].querySelector(".team-tag--member")).toHaveTextContent("Docs lead");
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
  // The project's own page nests them the same way, and its search keeps the chain above a match.
  const page = await openProjectPage(user, "docs-site");
  const agents = () => page.getByRole("region", { name: "Agents" });
  await waitFor(() => expect(all('.row[data-depth="2"]', agents())).toHaveLength(2));
  expect(all('.row[data-depth="1"]', agents())).toHaveLength(2);
  await user.type(page.getByLabelText("Search docs-site"), "endpoint");
  await waitFor(() => expect(all(".row .row__title", agents()).map((el) => el.textContent)).toEqual(["Docs lead", "API reference lead", "Endpoint examples"]));
});

test("folding a manager hides its whole subtree, folding a sub-manager only its own team", async () => {
  const { user } = await openApp();
  const docs = () => group("docs-site");
  const sub = () => one(docs(), "API reference lead");
  const lead = () => one(docs(), "Docs lead");
  await user.click(await waitFor(() => within(sub()).getByRole("button", { name: "Hide API reference lead’s team" })));
  await waitFor(() => expect(titled(docs(), "Endpoint examples")).toHaveLength(0));
  expect(titled(docs(), "Error codes table")).toHaveLength(0);
  expect(one(docs(), "Changelog sweep")).toHaveClass("row--member");
  expect(sub().querySelector(".row__folded")).toHaveTextContent(/^2 hidden$/);
  // The manager above hides everything beneath it, and counts it all.
  await user.click(within(lead()).getByRole("button", { name: "Hide Docs lead’s team" }));
  await waitFor(() => expect(memberRows(docs())).toHaveLength(0));
  expect(lead().querySelector(".row__folded")).toHaveTextContent(/^4 hidden$/);
  // Unfolded again, the sub-manager's own fold still holds.
  await user.click(within(lead()).getByRole("button", { name: "Show Docs lead’s team" }));
  await waitFor(() => expect(one(docs(), "API reference lead")).toHaveClass("row--member"));
  expect(titled(docs(), "Endpoint examples")).toHaveLength(0);
  await user.click(within(sub()).getByRole("button", { name: "Show API reference lead’s team" }));
  await waitFor(() => expect(one(docs(), "Endpoint examples")).toHaveAttribute("data-depth", "2"));
});

test("a sub-manager leaves its team keeping its own, and a manager never joins a team beneath it", async () => {
  // Every row of a project shows, as the HUD manager's team joins docs-site.
  const { user } = await openApp("#/", { prefs: { projectLimit: "0" } });
  const docs = () => group("docs-site");
  // A manager joins another's team: the HUD manager and its team go beneath Docs lead.
  await selectAgents(user);
  await check(user, "Docs lead");
  await user.click(barButton("Add to Manager…"));
  await waitFor(() => expect(all(".project-option", addDialog()).length).toBeGreaterThan(0));
  // Nothing in its own team, at any depth, can take it.
  for (const title of ["Docs lead", "API reference lead", "Endpoint examples", "Error codes table", "Changelog sweep", "Master"]) expect(choice(title)).toHaveLength(0);
  await user.click(within(addDialog()).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add to Manager" })).toBeNull());
  await check(user, "Docs lead");
  await check(user, "Fix the HUD resize");
  await user.click(barButton("Add to Manager…"));
  await user.click(await waitFor(() => choice("Docs lead")[0] ?? Promise.reject(new Error("no Docs lead"))));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Added 1 agent to Docs lead$/));
  await waitFor(() => expect(one(docs(), "Fix the HUD resize")).toHaveAttribute("data-depth", "1"));
  expect(one(docs(), "Web client parity")).toHaveAttribute("data-depth", "2");
  // A sub-manager's menu offers leaving its team, never dissolving its own.
  await rightClick(user, one(docs(), "API reference lead"));
  await screen.findByRole("menuitem", { name: "Remove from Docs lead’s Team" });
  expect(screen.queryByRole("menuitem", { name: "Stop Managing" })).toBeNull();
  await user.click(screen.getByRole("menuitem", { name: "Remove from Docs lead’s Team" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Removed from Docs lead's team$/));
  await waitFor(() => expect(one(docs(), "API reference lead")).not.toHaveClass("row--member"));
  expect(managerTag(one(docs(), "API reference lead"))).toHaveTextContent(/^Manager$/);
  await waitFor(() => expect(one(docs(), "Endpoint examples")).toHaveAttribute("data-depth", "1"));
});

test("selects agents and starts a manager for them with a request", async () => {
  const { user } = await openApp();
  await selectAgents(user);
  // Never the Master, nor a project.
  expect(screen.queryByRole("checkbox", { name: "Select Master" })).toBeNull();
  expect(all(".sidebar .project").flatMap((p) => within(p).queryAllByRole("checkbox"))).toHaveLength(0);
  await check(user, "Checkout copy");
  await user.keyboard("{Control>}");
  await check(user, "Product photos");
  await user.keyboard("{/Control}");
  await waitFor(() => expect(screen.getByRole("checkbox", { name: "Select Product photos" })).toHaveAttribute("aria-checked", "true"));
  expect(bar()).toHaveTextContent("2 selected");
  // Neither is in a team.
  expect(within(bar()!).queryByRole("button", { name: "Remove from Manager" })).toBeNull();
  await user.click(barButton("New Manager"));
  const dialog = () => within(screen.getByRole("dialog", { name: "New manager" }));
  await waitFor(() => expect(dialog().getByRole("list", { name: "Team" })).toBeInTheDocument());
  expect(dialog().queryByRole("radiogroup", { name: "Type" })).toBeNull();
  const team = within(dialog().getByRole("list", { name: "Team" })).getAllByRole("listitem");
  expect(team).toHaveLength(2);
  expect(team[0]).toHaveTextContent("Checkout copy");
  expect(team[1]).toHaveTextContent("Product photos");
  // It starts where the first of them runs.
  expect(await dialog().findByRole("option", { name: /acme-art\.shop/ })).toHaveAttribute("aria-selected", "true");
  await user.click(dialog().getByLabelText("Request"));
  await user.paste("Ship the spring sale.\nKeep the copy short.");
  await user.click(dialog().getByRole("button", { name: "Start manager" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New manager" })).toBeNull());
  // Its chat opens at once, starting.
  await screen.findByRole("main", { name: "New manager" });
  expect(bar()).toBeNull();
  const shop = () => group("acme-art.shop");
  const manager = () => all(".row", shop()).find((r) => r.textContent?.includes("New manager"));
  await waitFor(() => expect(managerTag(manager()!)).not.toBeNull());
  expect(one(shop(), "Checkout copy")).toHaveClass("row--member");
  expect(one(shop(), "Product photos")).toHaveClass("row--member");
  // Its brief carries the request.
  await user.click(manager()!.querySelector<HTMLElement>(".row__link") ?? manager()!);
  await waitFor(() => expect(screen.getByRole("main", { name: "New manager" }).querySelector(".message--owner")).toHaveTextContent("Ship the spring sale."));
});

test("adds agents to a manager from another project, and warns when it was not told", async () => {
  const { user } = await openApp();
  await selectAgents(user);
  await check(user, "Checkout copy");
  await user.click(barButton("Add to Manager…"));
  const choices = () => all(".project-option", addDialog());
  // Managers first; never the Master or the chosen. A member of a team may manage one.
  await waitFor(() => expect(choices()[0]).toHaveTextContent("Fix the HUD resize"));
  expect(choices()[0]).toHaveTextContent("manages 2 agents");
  for (const title of ["Master", "Checkout copy"]) expect(choices().filter((c) => c.textContent?.includes(title))).toHaveLength(0);
  expect(choices().filter((c) => c.textContent?.includes("Web client parity"))).toHaveLength(1);
  await user.click(choice("Fix the HUD resize")[0]);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add to Manager" })).toBeNull());
  await waitFor(() => expect(toast()).toHaveTextContent(/^Added 1 agent to Fix the HUD resize$/));
  expect(bar()).toBeNull();
  // It shows beneath its manager, and in its own project managed by it.
  await waitFor(() => expect(one(group("vendetta"), "Checkout copy")).toHaveClass("row--member"));
  expect(one(group("acme-art.shop"), "Checkout copy").querySelector(".managed-by")).toHaveTextContent(/^Managed by Fix the HUD resize$/);
  expect(byTitle("Fix the HUD resize").querySelector(`.team-tag--manager[title="Manager of 3 agents"]`)).not.toBeNull();
  // A manager that was not told still has its new member.
  await mock(`/fail?request=notice&message=${encodeURIComponent("It is waiting on an approval")}`);
  await selectAgents(user);
  await check(user, "Product photos");
  await user.click(barButton("Add to Manager…"));
  await user.click(await waitFor(() => choice("Fix the HUD resize")[0] ?? Promise.reject(new Error("no choice"))));
  await waitFor(() => expect(document.querySelector(".toast--warning")).toHaveTextContent("was not told: It is waiting on an approval"));
  await waitFor(() => expect(byTitle("Fix the HUD resize").querySelector(`.team-tag--manager[title="Manager of 4 agents"]`)).not.toBeNull());
});

test("removes agents from their manager, and confirms before dissolving a team", async () => {
  const { user } = await openApp();
  // A member's own menu.
  await rightClick(user, byTitle("Resumed audit"));
  await user.click(await screen.findByRole("menuitem", { name: "Remove from Fix the HUD resize’s Team" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Removed from Fix the HUD resize's team$/));
  await waitFor(() => expect(byTitle("Resumed audit")).not.toHaveClass("row--member"));
  await waitFor(() => expect(byTitle("Fix the HUD resize").querySelector(`.team-tag--manager[title="Manager of 1 agent"]`)).not.toBeNull());
  // A selection with a manager: it may join a team, and its team ends only once confirmed.
  await selectAgents(user);
  await check(user, "Fix the HUD resize");
  await waitFor(() => expect(barButton("New Manager")).toBeEnabled());
  expect(barButton("Add to Manager…")).toBeEnabled();
  await user.click(barButton("Remove from Manager"));
  const name = "Stop managing Fix the HUD resize's team?";
  const confirm = () => within(screen.getByRole("dialog", { name }));
  await waitFor(() => expect(all(".confirm__items li", screen.getByRole("dialog", { name })).map((li) => li.textContent?.trim())).toEqual(["Fix the HUD resize: 1 agent"]));
  await user.click(confirm().getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name })).toBeNull());
  expect(byTitle("Web client parity")).toHaveClass("row--member");
  await user.click(barButton("Remove from Manager"));
  await user.click(await waitFor(() => confirm().getByRole("button", { name: "Stop Managing" })));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Stopped managing$/));
  await waitFor(() => expect(memberRows(group("vendetta"))).toHaveLength(0));
  await waitFor(() => expect(managerTag(byTitle("Fix the HUD resize"))).toBeNull());
  expect(bar()).toBeNull();
});

test("stops a manager managing from its menu, once confirmed", async () => {
  const { user } = await openApp();
  await rightClick(user, byTitle("Fix the HUD resize"));
  await user.click(await screen.findByRole("menuitem", { name: "Stop Managing" }));
  const confirm = await screen.findByRole("dialog", { name: "Stop managing Fix the HUD resize's team?" });
  expect(confirm).toHaveTextContent("2 agents leave the team");
  await user.click(within(confirm).getByRole("button", { name: "Stop Managing" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Stopped managing$/));
  await waitFor(() => expect(memberRows(group("vendetta"))).toHaveLength(0));
  // The Master's menu never offers it.
  await rightClick(user, byTitle("Master"));
  await waitFor(() => expect(screen.getAllByRole("menuitem").length).toBeGreaterThan(0));
  expect(screen.queryByRole("menuitem", { name: "Stop Managing" })).toBeNull();
  expect(screen.queryByRole("menuitem", { name: /^Remove from / })).toBeNull();
});

test("selects a range with Shift, and Escape stops selecting", async () => {
  const { user } = await openApp();
  await selectAgents(user);
  await check(user, "Release notes");
  await user.keyboard("{Shift>}");
  await check(user, "Fix the HUD resize");
  await user.keyboard("{/Shift}");
  await waitFor(() => expect(bar()).toHaveTextContent("2 selected"));
  await check(user, "Fix the HUD resize");
  await waitFor(() => expect(bar()).toHaveTextContent("1 selected"));
  await user.keyboard("{Escape}");
  await waitFor(() => expect(bar()).toBeNull());
  expect(within(sidebar()).queryAllByRole("checkbox")).toHaveLength(0);
  // Rows open their chats again.
  await openTitled(user, "Release notes");
  await screen.findByRole("main", { name: "Release notes" });
});

const newAgent = () => within(document.querySelector<HTMLElement>(".sidebar__head")!).getByRole("button", { name: "New agent" });
const newChat = () => within(screen.getByRole("dialog", { name: "New chat" }));

async function asManager(user: User) {
  await user.click(newChat().getByRole("button", { name: "Type: Agent" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /^Manager/ }));
}

test("chooses an agent or a manager in the new-agent flow, a manager starting only when asked", async () => {
  const { user } = await openApp();
  await user.click(newAgent());
  await waitFor(() => expect(newChat().getByRole("button", { name: "Type: Agent" })).toBeInTheDocument());
  expect(newChat().queryByRole("textbox", { name: "Request" })).toBeNull();
  await asManager(user);
  await waitFor(() => expect(newChat().getByRole("textbox", { name: "Request" })).toBeInTheDocument());
  // Picking its project starts nothing: the request comes first.
  await pickProject(user, "dot");
  expect(toast()).toBeNull();
  await user.type(newChat().getByRole("textbox", { name: "Request" }), "Set up the dotfiles repo.");
  // Its start fails: its chat says so, with Retry, and its row stays.
  await mock("/start?scenario=failed&step=200");
  await user.click(newChat().getByRole("button", { name: "Start in dot" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New chat" })).toBeNull());
  await waitFor(() => expect(document.querySelector(".chat .start .start__title")).toHaveTextContent(/^The manager didn't start$/));
  expect(within(document.querySelector<HTMLElement>(".chat .start")!).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  const manager = all(".row", group("dot")).find((r) => r.textContent?.includes("New manager"))!;
  expect(manager.querySelector(`.team-tag--manager[title="Manager of 0 agents"]`)).not.toBeNull();
});

/** A segmented choice's options and the one that is on. */
function segments(dialog: HTMLElement, name: string) {
  const group = within(within(dialog).getByRole("radiogroup", { name }));
  return { options: group.getAllByRole("radio").map((r) => r.textContent), on: group.getByRole("radio", { checked: true }).textContent };
}

/** On the new chat screen: picks a provider from its chip. */
async function pickProvider(user: User, name: string | RegExp) {
  await user.click(newChat().getByRole("button", { name: /^Provider: / }));
  await user.click(await screen.findByRole("menuitemradio", { name }));
}

/** On the new chat screen: opens the model and effort chip's dialog. */
async function choices(user: User) {
  await user.click(await newChat().findByRole("button", { name: /^Model and effort/ }));
  return screen.findByRole("dialog", { name: "Model and effort" });
}
async function closeChoices(user: User) {
  await user.click(within(screen.getByRole("dialog", { name: "Model and effort" })).getByRole("button", { name: "Done" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Model and effort" })).toBeNull());
}
const radioIn = (dialog: HTMLElement, group: string, name: string | RegExp) => within(within(dialog).getByRole("radiogroup", { name: group })).getByRole("radio", { name });

/** On the new chat screen: picks a project from its menu. */
async function pickProject(user: User, name: string) {
  await user.click(newChat().getByRole("button", { name: /^Project: / }));
  await user.type(await newChat().findByRole("textbox", { name: "Find a project" }), name);
  await user.click(await newChat().findByRole("option", { name: new RegExp(`^${name}`) }));
}

test("starts an agent on a model and effort of its provider's, sending only what was chosen", async () => {
  const { user } = await openApp();
  await user.click(newAgent());
  await screen.findByRole("dialog", { name: "New chat" });
  // The server's default provider, Claude, suggests its models.
  let dialog = await choices(user);
  expect(segments(dialog, "Model")).toEqual({ options: ["Default", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"], on: "Default" });
  expect(segments(dialog, "Effort")).toEqual({ options: ["Default", "low", "medium", "high", "xhigh", "max"], on: "Default" });
  // A provider keeps only what it has: an effort it takes, never another's model.
  await user.click(radioIn(dialog, "Effort", "high"));
  await user.click(within(dialog).getByRole("radio", { name: "Opus 5.5" }));
  await closeChoices(user);
  expect(newChat().getByRole("button", { name: /^Model and effort/ })).toHaveAccessibleName("Model and effort: Opus 5.5, high");
  await pickProvider(user, "Codex");
  dialog = await choices(user);
  expect(segments(dialog, "Model")).toEqual({ options: ["Default", "Other…"], on: "Default" });
  expect(segments(dialog, "Effort")).toEqual({ options: ["Default", "minimal", "low", "medium", "high", "xhigh"], on: "high" });
  await closeChoices(user);
  await pickProvider(user, "OMP");
  dialog = await choices(user);
  expect(segments(dialog, "Effort").on).toBe("high");
  await user.click(radioIn(dialog, "Effort", "max"));
  await closeChoices(user);
  await pickProvider(user, "Codex");
  dialog = await choices(user);
  expect(segments(dialog, "Effort").on).toBe("Default");
  await closeChoices(user);
  // OpenCode takes no effort.
  await pickProvider(user, "OpenCode");
  dialog = await choices(user);
  expect(within(dialog).queryByRole("radiogroup", { name: "Effort" })).toBeNull();
  await closeChoices(user);
  // Any other model can be typed, as one word.
  await pickProvider(user, "Claude");
  dialog = await choices(user);
  await user.click(within(dialog).getByRole("radio", { name: "Other…" }));
  const model = await waitFor(() => within(dialog).getByLabelText("Model name"));
  await waitFor(() => expect(model).toHaveFocus());
  await user.type(model, "two words");
  await waitFor(() => expect(within(dialog).getByText("A model name is one word.")).toBeInTheDocument());
  expect(within(dialog).getByRole("button", { name: "Done" })).toBeDisabled();
  await user.click(radioIn(dialog, "Effort", "xhigh"));
  await user.clear(model);
  await user.type(model, "claude-opus-4-1");
  await closeChoices(user);
  await pickProject(user, "dot");
  await user.type(newChat().getByRole("textbox", { name: "First message" }), "Sort the dotfiles");
  await user.click(newChat().getByRole("button", { name: "Start in dot" }));
  await poll(launched, (l) => expect(l).toEqual([{ project_id: recordId("dot"), provider: "claude", model: "claude-opus-4-1", effort: "xhigh", login: { provider: "claude", source: "own" }, prompt: "Sort the dotfiles" }]));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "New chat" })).toBeNull());
  // Left on its defaults, it sends neither.
  await user.click(newAgent());
  await screen.findByRole("dialog", { name: "New chat" });
  dialog = await choices(user);
  expect(segments(dialog, "Model").on).toBe("Default");
  await closeChoices(user);
  await pickProvider(user, /^Default/);
  await pickProject(user, "dot");
  await user.type(newChat().getByRole("textbox", { name: "First message" }), "Again");
  await user.click(newChat().getByRole("button", { name: "Start in dot" }));
  await poll(async () => (await launched()).length, (n) => expect(n).toBe(2));
  expect((await launched())[1]).toEqual({ project_id: recordId("dot"), login: { provider: "claude", source: "own" }, prompt: "Again" });
});

test("starts a manager on a model and effort, and its team's, sending only the team parts set", async () => {
  const { user } = await openApp();
  await user.click(newAgent());
  await screen.findByRole("dialog", { name: "New chat" });
  let dialog = await choices(user);
  expect(within(dialog).queryByRole("radiogroup", { name: "Team model" })).toBeNull();
  await closeChoices(user);
  await asManager(user);
  // Default is the config's team choice, named where it has one.
  dialog = await choices(user);
  expect(segments(dialog, "Team model")).toEqual({ options: ["Default (sonnet)", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"], on: "Default (sonnet)" });
  expect(segments(dialog, "Team effort")).toEqual({ options: ["Default (high)", "low", "medium", "high", "xhigh", "max"], on: "Default (high)" });
  await closeChoices(user);
  await pickProvider(user, "Codex");
  dialog = await choices(user);
  expect(segments(dialog, "Team model")).toEqual({ options: ["Default", "Other…"], on: "Default" });
  expect(segments(dialog, "Team effort").options[0]).toBe("Default");
  await closeChoices(user);
  await pickProvider(user, "Claude");
  dialog = await choices(user);
  await user.click(radioIn(dialog, "Model", "Haiku 5.5"));
  await user.click(radioIn(dialog, "Effort", "low"));
  // Its team runs on a typed model, checked as its own is, and the config's effort.
  await user.click(radioIn(dialog, "Team model", "Other…"));
  const teamModel = await waitFor(() => within(dialog).getByLabelText("Team model name"));
  await waitFor(() => expect(teamModel).toHaveFocus());
  await user.type(teamModel, "two words");
  await waitFor(() => expect(within(dialog).getByText("A model name is one word.")).toBeInTheDocument());
  expect(within(dialog).getByRole("button", { name: "Done" })).toBeDisabled();
  await user.clear(teamModel);
  await user.type(teamModel, "claude-opus-4-1");
  await closeChoices(user);
  await pickProject(user, "dot");
  await user.type(newChat().getByRole("textbox", { name: "Request" }), "Tidy the dotfiles");
  await user.click(newChat().getByRole("button", { name: "Start in dot" }));
  await screen.findByRole("main", { name: "New claude manager" });
  expect(await launched()).toEqual([{ project_id: recordId("dot"), provider: "claude", model: "claude-haiku-5-5", effort: "low", login: { provider: "claude", source: "own" }, manager: true, task: "Tidy the dotfiles", team: { claude: { model: "claude-opus-4-1" } } }]);
  // Its chat shows what its team runs on.
  await openTitled(user, "New claude manager");
  await user.click(await waitFor(() => main("New claude manager").getByRole("button", { name: "More" })));
  await user.click(await screen.findByRole("menuitem", { name: "Team model & effort…" }));
  await screen.findByRole("dialog", { name: "Team model & effort" });
  const teamDialog = () => screen.getByRole("dialog", { name: "Team model & effort" });
  await waitFor(() => expect(within(teamDialog()).getByLabelText("Claude model name")).toHaveValue("claude-opus-4-1"));
  expect(segments(teamDialog(), "Claude effort").on).toBe("Default (high)");
  await user.click(within(teamDialog()).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Team model & effort" })).toBeNull());
  // Left on the config's, it sends no team.
  await user.click(newAgent());
  await screen.findByRole("dialog", { name: "New chat" });
  await asManager(user);
  await pickProvider(user, "Codex");
  dialog = await choices(user);
  await user.click(radioIn(dialog, "Team effort", "high"));
  await user.click(radioIn(dialog, "Team effort", "Default"));
  await closeChoices(user);
  await pickProject(user, "dot");
  await user.type(newChat().getByRole("textbox", { name: "Request" }), "Again");
  await user.click(newChat().getByRole("button", { name: "Start in dot" }));
  await poll(async () => (await launched()).length, (n) => expect(n).toBe(2));
  expect((await launched())[1]).toEqual({ project_id: recordId("dot"), provider: "codex", login: { provider: "codex", source: "own" }, manager: true, task: "Again" });
});

test("finds a project by name or folder from the keyboard, most recently used first", async () => {
  const { user } = await openApp();
  await user.click(newAgent());
  await screen.findByRole("dialog", { name: "New chat" });
  const button = () => newChat().getByRole("button", { name: /^Project: / });
  await user.click(button());
  const find = () => newChat().queryByRole("textbox", { name: "Find a project" });
  await waitFor(() => expect(find()).toHaveFocus());
  const dialogEl = () => screen.getByRole("dialog", { name: "New chat" });
  const names = () => all(".project-option__name", dialogEl()).map((el) => el.textContent);
  const highlighted = () => dialogEl().querySelector(".project-option.is-active .project-option__name")?.textContent;
  // Chats, then the server's order, never alphabetical.
  await waitFor(() => expect(names()[0]).toBe("Chats"));
  expect(names().slice(0, 5)).toEqual(["Chats", "vendetta", "peak-coach", "homelab", "dot"]);
  expect(newChat().getByRole("option", { name: /^peak-coach/ })).toHaveTextContent("~/projects/peak-coach");
  // Names starting with it, then names with it, then folders.
  const typeIn = async (text: string) => {
    await user.clear(find()!);
    await user.type(find()!, text);
  };
  await typeIn("PE");
  await waitFor(() => expect(names()).toEqual(["peak-coach", "recipes", "tax-2026"]));
  expect(highlighted()).toBe("peak-coach");
  await typeIn("infra");
  await waitFor(() => expect(names()).toEqual(["homelab", "router-firmware"]));
  await typeIn("~/notes");
  await waitFor(() => expect(names()).toEqual(["kernel-notes", "recipes"]));
  await typeIn("pe");
  await waitFor(() => expect(names()).toEqual(["peak-coach", "recipes", "tax-2026"]));
  await user.keyboard("{ArrowDown}{ArrowDown}");
  await waitFor(() => expect(highlighted()).toBe("tax-2026"));
  await user.keyboard("{ArrowUp}");
  await waitFor(() => expect(highlighted()).toBe("recipes"));
  await user.keyboard("{ArrowDown}{Enter}");
  // Enter picks it; the menu closes and nothing starts until Send.
  await waitFor(() => expect(button()).toHaveAccessibleName("Project: tax-2026"));
  expect(find()).toBeNull();
  expect(await launched()).toEqual([]);
});

test("a sandbox agent carries its sandbox's badge in its project's header, chat, and history, on its row while down, dimmed with its state while the sandbox takes no input", async () => {
  const { user } = await openApp("#/");
  const badge = (scope: HTMLElement, name: string) => within(scope).getByRole("img", { name });
  // Local agents have none.
  expect(byTitle("Checkout copy").querySelector(".sandbox-mark")).toBeNull();
  // Its project's header marks the sandbox; the row under it leaves the badge out while the sandbox runs, and shows it, dimmed, while it is down.
  await waitFor(() => expect(badge(group("groceries").querySelector<HTMLElement>(".project")!, "Sandbox groceries")).toBeInTheDocument());
  expect(byTitle("Pantry sync").querySelector(".sandbox-mark")).toBeNull();
  await mock("/sandbox?name=groceries&state=unreachable");
  await waitFor(() => expect(badge(byTitle("Pantry sync"), "Sandbox groceries, unreachable")).toHaveClass("is-down"));
  await mock("/sandbox?name=groceries&state=running");
  await waitFor(() => expect(byTitle("Pantry sync").querySelector(".sandbox-mark")).toBeNull());
  // A stopped sandbox's conversation is exited, its badge dimmed with the state.
  await user.click(screen.getByRole("radio", { name: "History" }));
  const historyRow = (text: string) => all(".sidebar .row--history").find((r) => r.textContent?.includes(text))!;
  await waitFor(() => expect(badge(historyRow("Watering plan"), "Sandbox garden, stopped")).toHaveClass("is-down"));
  expect(badge(historyRow("Watering plan"), "Sandbox garden, stopped")).toHaveTextContent("stopped");
  // Out of reach: its last state stays, dimmed.
  await mock("/sandbox?name=groceries&state=unreachable");
  await waitFor(() => expect(badge(historyRow("Pantry sync"), "Sandbox groceries, unreachable")).toBeInTheDocument());
  go("#/topic/t9");
  const head = () => screen.getByRole("main", { name: "Pantry sync" }).querySelector<HTMLElement>(".chat__head")!;
  await waitFor(() => expect(badge(head(), "Sandbox groceries, unreachable")).toBeInTheDocument());
  await mock("/sandbox?name=groceries&state=running");
  await waitFor(() => expect(badge(head(), "Sandbox groceries")).toBeInTheDocument());
  // Its project's own page names the project already: the row leaves the badge out.
  go("#/project/groceries");
  const listed = () => all(".row", screen.getByRole("main", { name: "groceries" })).find((r) => r.textContent?.includes("Pantry sync"));
  await waitFor(() => expect(listed()).toBeDefined());
  expect(listed()!.querySelector(".sandbox-mark")).toBeNull();
});

test("a sandbox refusal shows the worker's sentence where it was asked, never as something to retry", async () => {
  const { user } = await openApp("#/topic/t9");
  await mock("/sandbox?name=groceries&state=stopped");
  const chat = () => screen.getByRole("main", { name: "Pantry sync" });
  await waitFor(() => expect(within(chat()).getByRole("img", { name: "Sandbox groceries, stopped" })).toBeInTheDocument());
  await user.type(screen.getByLabelText("Message", { exact: true }), "Restock the list");
  await user.keyboard("{Enter}");
  const mine = () => all(".message--owner", chat()).find((m) => m.textContent?.includes("Restock the list"));
  await waitFor(() => expect(mine()).toHaveTextContent("The sandbox groceries is stopped. Resume the conversation to start it."));
  expect(within(mine()!).queryByText("Retry")).toBeNull();
  expect(within(mine()!).queryByRole("button", { name: "Send again" })).toBeNull();
  await rightClick(user, mine()!.querySelector(".bubble")!);
  await user.click(await screen.findByRole("menuitem", { name: "Discard" }));
  await waitFor(() => expect(mine()).toBeUndefined());
  // A menu action refused the same way says why, with nothing about it maybe having happened.
  const sentence = "The sandbox groceries is out of reach; nothing was sent.";
  await mock(`/fail?request=agents.keep&reason=sandbox_unreachable&message=${encodeURIComponent(sentence)}`);
  await user.click(within(chat()).getByRole("button", { name: "More" }));
  await user.click(await screen.findByRole("menuitem", { name: "Keep" }));
  await waitFor(() => expect(toast()).toHaveTextContent(new RegExp(`^${sentence.replace(/[.;]/g, "\\$&")}$`)));
});

test("Team model & effort says so when Vendetta lists no providers, and Try again reads them", async () => {
  const { user } = await openApp();
  await mock("/fail?request=agents.options&message=Busy");
  await openTitled(user, "Fix the HUD resize");
  await user.click(await waitFor(() => main("Fix the HUD resize").getByRole("button", { name: "More" })));
  await user.click(await screen.findByRole("menuitem", { name: "Team model & effort…" }));
  const dialog = () => within(screen.getByRole("dialog", { name: "Team model & effort" }));
  await waitFor(() => expect(dialog().getByText("Vendetta did not list the providers.")).toBeInTheDocument());
  expect(dialog().queryByText("Loading team settings")).toBeNull();
  await mock("/fail?request=agents.options&clear");
  await user.click(dialog().getByRole("button", { name: "Try again" }));
  await waitFor(() => {
    const regions = dialog().getAllByRole("region").map((r) => r.textContent ?? "");
    expect(regions).toHaveLength(4);
    [/^Claude/, /^Codex/, /^OMP/, /^OpenCode/].forEach((re, i) => expect(regions[i]).toMatch(re));
  });
});

test("providers show as their own marks in the chat's header and the new chat's provider choice", async () => {
  const { user } = await openApp("#/topic/t1");
  const header = screen.getByRole("main", { name: "Web client parity" }).querySelector<HTMLElement>(".chat__title")!;
  await waitFor(() => expect(within(header).getByRole("img", { name: "Claude" })).toHaveAttribute("data-provider", "claude"));
  await user.click(screen.getAllByRole("button", { name: "New agent" })[0]);
  const chip = () => newChat().getByRole("button", { name: /^Provider: / });
  // The server's default, Claude, leads the chip by its mark; its name stays the chip's.
  await waitFor(() => expect(all("[data-provider=claude] img:not(.is-dark)", chip())).toHaveLength(1));
  expect(chip()).toHaveAccessibleName("Provider: Claude");
  await user.click(chip());
  const codex = () => screen.getByRole("menuitemradio", { name: "Codex" });
  await waitFor(() => expect(all("[data-provider=codex] img:not(.is-dark)", codex())).toHaveLength(1));
  await user.click(codex());
  await waitFor(() => expect(all("[data-provider=codex]", chip())).toHaveLength(1));
});

test("a member's row menu opens its manager", async () => {
  const { user } = await openApp("#/");
  await user.click(screen.getByRole("radio", { name: "History" }));
  const hist = (title: string) => all(".row--history").find((r) => r.querySelector(".row__title")?.textContent === title);
  await rightClick(user, await waitFor(() => hist("Web client parity") ?? Promise.reject(new Error("no row"))));
  const menu = await screen.findByRole("menu");
  expect(within(menu).getAllByRole("menuitem")[1]).toHaveTextContent(/^Open manager$/);
  await user.click(within(menu).getByRole("menuitem", { name: "Open manager" }));
  await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t2$/));
  // The chat list's own menu has it too, where the row is away from its manager: in its own project.
  await user.click(screen.getByRole("radio", { name: "Chats" }));
  const alone = await waitFor(() => one(group("acme-art.shop"), "Changelog sweep"));
  await rightClick(user, alone);
  expect(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Open manager" })).toBeInTheDocument();
});
