// The web client against the mock endpoint: managers and their teams.
// Whether a row's or header's name fits beside its tag, how tags look, and where a press on a
// member tag lands are layout: e2e/teams.spec.ts.
import { expect, test } from "vitest";
import { all, chatTitle, doAction, go, launched, mock, newAgent, openAbout, openApp, openProject, poll, recordId, reloadApp, screen, showHistory, startSelecting, strip, waitFor, within, type Opened } from "../test/app";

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
/** A manager's fold button under its title. */
const managerTag = (el: Element) => el.querySelector(".team-fold");

/** Opens the search from the chat list's button and types into it. */
async function searchFor(user: User, text: string) {
  await user.click(screen.getByRole("button", { name: "Search chats" }));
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
  await startSelecting(user);
  await waitFor(() => expect(bar()).not.toBeNull());
}
const check = (user: User, name: string) => user.click(screen.getByRole("checkbox", { name: `Select ${name}` }));
const barButton = (name: string) => within(bar()!).getByRole("button", { name });

/** An agent in the Add to manager dialog by its exact title, not by a member tag naming it. */
const addDialog = () => screen.getByRole("dialog", { name: "Add to manager" });
const choice = (title: string) => all(".project-option", addDialog()).filter((o) => o.querySelector(".project-option__title")?.textContent === title);

async function openProjectPage(user: User, name: string) {
  await openProject(user, all(".sidebar .project").find((el) => el.dataset.project === name)!);
  return within(await screen.findByRole("main", { name }));
}

const memberRows = (scope: ParentNode) => all(".row--member", scope);

test("nests a manager's team beneath it, marks the manager, and never the Master", async () => {
  const { user } = await openApp();
  const manager = () => byTitle("Fix the HUD resize");
  await waitFor(() => expect(managerTag(manager())).not.toBeNull());
  expect(manager()).not.toHaveClass("row--member");
  expect(byTitle("Release notes")).not.toHaveClass("row--member");
  expect(managerTag(manager())).toHaveAccessibleName("Hide 2 agents");
  expect(managerTag(manager())).toHaveAttribute("title", "Hide 2 agents");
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
  await user.click(await waitFor(() => chatTitle("Fix the HUD resize")));
  await user.click(await screen.findByRole("menuitem", { name: "New agent in team…" }));
  const chat = within(await screen.findByRole("dialog", { name: "New agent" }));
  expect(chat.getByTestId("new-chat-in-team")).toHaveTextContent(/^Joins Fix the HUD resize's team$/);
  // Sent to its manager's team, never to the Master.
  expect(chat.queryByRole("button", { name: "Send to Master" })).toBeNull();
  await user.type(chat.getByRole("textbox", { name: "First message" }), "Check the HUD on a second monitor");
  await user.click(await chat.findByRole("button", { name: "Start the agent in vendetta" }));
  await poll(async () => (await launched()).at(-1), (last) => expect(last).toMatchObject({ in_team: "t2", prompt: "Check the HUD on a second monitor" }));
  // Beneath its manager, muted, never at the top level first.
  const created = () => all(".row", group("vendetta")).filter((r) => /^New /.test(r.querySelector(".row__title")?.textContent ?? ""));
  await waitFor(() => expect(created()).toHaveLength(1));
  expect(created()[0]).toHaveClass("row--member");
});

test("names a member's manager in History and its chat, never in the row beneath it, and tags no manager", async () => {
  const { user } = await openApp();
  await waitFor(() => expect(managerTag(byTitle("Docs lead"))).toHaveAccessibleName("Hide 4 agents"));
  // Beneath its manager, from another project, a member is nested and left out of its own project's sidebar list. Neither wears a tag.
  expect(one(group("docs-site"), "Changelog sweep")).toHaveClass("row--member");
  expect(titled(group("acme-art.shop"), "Changelog sweep")).toHaveLength(0);
  expect(all(".sidebar .row--chat .team-tag")).toHaveLength(0);
  expect(one(group("docs-site"), "Changelog sweep").querySelector(".row__under")).toBeNull();
  // The search lists it once.
  await searchFor(user, "sweep");
  await waitFor(() => expect(found("Changelog sweep")).toHaveLength(1));
  await user.keyboard("{Escape}");
  // History lists every agent away from its manager.
  await showHistory(user);
  const hist = (title: string) => all(".sidebar .row--history").find((r) => r.querySelector(".row__title")?.textContent === title)!;
  await waitFor(() => expect(hist("Fix the HUD resize").querySelector(".state-dot.tone-ask")).toHaveAccessibleName("Question waiting"));
  // A member's manager goes on the last line, so its own name keeps the first.
  const parity = hist("Web client parity");
  expect([...parity.querySelector(".row__bottom")!.children].map((el) => el.textContent)).toEqual(["vendetta", "under Fix the HUD resize"]);
  // Its harness's logo leads that line, named for assistive technology.
  expect(within(parity.querySelector<HTMLElement>(".place")!).getByRole("img", { name: "Claude" })).toBeInTheDocument();
  // Its harness's own logo, not the generic icon.
  // (The browser shows one of its light and dark logos: count the light one.)
  await waitFor(() => expect(all(".place [data-provider=claude] img:not(.is-dark)", hist("Web client parity"))).toHaveLength(1));
  expect(hist("Changelog sweep").querySelector(".row__under")).toHaveTextContent("under Docs lead");
  // A manager wears no tag beside its name.
  expect(hist("Fix the HUD resize").querySelector(".state-dot.tone-ask")).toHaveAccessibleName("Question waiting");
  expect(all(".team-tag", hist("Fix the HUD resize"))).toHaveLength(0);
  expect(hist("Release notes").querySelector(".row__under")).toBeNull();
  // A member's chat names its manager under its own name; its info window opens the manager's chat.
  go("#/topic/t1");
  await waitFor(() => expect(screen.getByRole("main", { name: "Web client parity" }).querySelector(".chat__place .is-manager")).toHaveTextContent(/under Fix the HUD resize$/));
  const manager = within(await openAbout(user, "Web client parity")).getByRole("region", { name: "Manager" });
  await user.click(within(manager).getByRole("button", { name: /Fix the HUD resize/ }));
  await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t2$/));
  await waitFor(() => expect(screen.getByRole("main", { name: "Fix the HUD resize" }).querySelector(".chat__head .state-dot.tone-ask")).toHaveAccessibleName("Question waiting"));
  // A manager's own info window lists its team, and how it does.
  const team = within(await openAbout(user, "Fix the HUD resize")).getByRole("region", { name: "Team" });
  expect(team.querySelector(".about__title")).toHaveTextContent("Team2 of 2 working");
  expect(within(team).getAllByRole("button").map((el) => el.querySelector(".about__mate-name")?.textContent)).toEqual(["Resumed audit", "Web client parity"]);
  await user.keyboard("{Escape}");
  // The overview's cards say so too: a manager's members under it, and a member's first manager.
  await doAction(user, "Overview");
  const overview = () => within(screen.getByRole("main", { name: "Overview" }));
  const card = (name: string) => overview().getByRole("group", { name });
  await waitFor(() => expect(overview().getByRole("button", { name: /^Team of Fix the HUD resize: 2 members/ })).toBeInTheDocument());
  expect(card("Web client parity").querySelector(".dash-team")).toHaveTextContent(/^under Fix the HUD resize$/);
  expect(card("Checkout copy").querySelector(".dash-team")).toBeNull();
});

test("a member's chat names its manager as it is called now, and none once its manager is gone", async () => {
  await openApp("#/topic/t12");
  const manager = () => screen.getByRole("main", { name: "Changelog sweep" }).querySelector(".chat__head .place__part.is-manager");
  await waitFor(() => expect(manager()).toHaveTextContent(/under Docs lead$/));
  await mock(`/retitle?topic=t11&title=${encodeURIComponent("Review team agents and await requests")}`);
  await waitFor(() => expect(manager()).toHaveTextContent(/under Review team agents and await requests$/));
  await mock("/forget?topic=t11");
  await waitFor(() => expect(manager()).toBeNull());
});

test("folds a manager's team from its row, which says how the team does either way, remembers it, and a search still finds its members", async () => {
  let { user } = await openApp();
  const manager = () => byTitle("Fix the HUD resize");
  const fold = () => within(manager()).getByRole("button", { name: "Hide 2 agents" });
  const unfold = () => within(manager()).getByRole("button", { name: "Show 2 agents" });
  const folded = () => manager().querySelector(".team-fold");
  const parityGone = () => expect(mentioning("Web client parity")).toHaveLength(0);
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "true"));
  // Only a manager with members beneath it wears the fold button.
  expect(all(".team-fold", group("vendetta"))).toHaveLength(1);
  await user.click(fold());
  await waitFor(() => expect(unfold()).toHaveAttribute("aria-expanded", "false"));
  expect(memberRows(group("vendetta"))).toHaveLength(0);
  parityGone();
  // The manager's last line says how its team does, hidden or not: Web client parity runs, Resumed audit starts.
  const team = () => manager().querySelector(".row__team");
  expect(team()).toHaveTextContent(/^2 of 2 working$/);
  expect(team()).toHaveClass("tone-live");
  expect(folded()).toHaveClass("is-collapsed");
  expect(folded()).toHaveAttribute("title", "Show 2 agents");
  // A hidden member asking says so on its manager's row, in the asking amber.
  await mock("/ask?topic=t1&question=release");
  await waitFor(() => expect(team()).toHaveTextContent(/^1 needs you$/));
  expect(team()).toHaveClass("tone-ask");
  expect(folded()).toHaveAttribute("aria-label", "Show 2 agents");
  // This device remembers it.
  ({ user } = await reloadApp());
  await waitFor(() => expect(folded()).toHaveClass("is-collapsed"));
  parityGone();
  expect(localStorage.getItem("vendetta.mock.foldedTeams")).toBe(JSON.stringify(["t2"]));
  // The search finds hidden members anyway, and the list keeps them hidden.
  await searchFor(user, "parity");
  await waitFor(() => expect(found("Web client parity")).toHaveLength(1));
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Search" })).toBeNull());
  parityGone();
  // Alt+Down steps over the hidden members, to the next chat in the project: Release notes.
  await openTitled(user, "Fix the HUD resize");
  await screen.findByRole("main", { name: "Fix the HUD resize" });
  await user.keyboard("{Alt>}{ArrowDown}{/Alt}");
  await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t3$/));
  // From the keyboard.
  unfold().focus();
  expect(unfold()).toHaveFocus();
  await user.keyboard("{Enter}");
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "true"));
  expect(memberRows(group("vendetta"))).toHaveLength(2);
  expect(folded()).not.toHaveClass("is-collapsed");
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
  // Docs lead manages API reference lead and Changelog sweep; API reference lead manages two of its own. Newest created first at each level.
  const lead = titles.indexOf("Docs lead");
  expect(titles.slice(lead, lead + 5)).toEqual(["Docs lead", "  API reference lead", "    Error codes table", "    Endpoint examples", "  Changelog sweep"]);
  // The sub-manager has its state ring and strip; nested beneath its manager, no member tag.
  const sub = one(docs(), "API reference lead");
  // Endpoint examples runs, so its team works: its avatar wears the green ring.
  expect(sub.querySelector(".state-dot.is-team")).toHaveAccessibleName("Team working");
  expect(sub.querySelector(".team-tag--member")).toBeNull();
  expect(within(sub).getByRole("button", { name: "Hide 2 agents" })).toBeInTheDocument();
  expect(managerTag(byTitle("Docs lead"))).toHaveAttribute("title", "Hide 4 agents");
  // The search says a member's direct manager in its line.
  await searchFor(user, "error codes");
  await waitFor(() => expect(found("Error codes table")[0]?.querySelector(".place")).toHaveTextContent("under API reference lead"));
  // The sub-manager shows its state and its manager in search.
  const box = within(screen.getByRole("dialog", { name: "Search" })).getByRole("combobox");
  await user.clear(box);
  await user.type(box, "API reference");
  await waitFor(() => expect(found("API reference lead")[0]?.querySelector(".state-dot.is-team")).toHaveAccessibleName("Team working"));
  expect(found("API reference lead")[0].querySelector(".place")).toHaveTextContent("under Docs lead");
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

test("a manager's ring keeps its dot in its own turn while anyone beneath it works, at any depth", async () => {
  const { user, store } = await openApp("#/topic/t11");
  const ring = (scope: Element) => scope.querySelector(".state-dot")!;
  const marks = () => [byTitle("Docs lead"), byTitle("API reference lead"), document.querySelector(".chat__glyph")!, document.querySelector(".about__state")!, document.querySelector(".strip__icon")!].map((el) => `${ring(el).getAttribute("aria-label")}${ring(el).querySelector(".state-dot__core") ? " ·" : ""}`);
  await waitFor(() => byTitle("Docs lead"));
  await openAbout(user, "Docs lead");
  await waitFor(() => expect(marks()).toEqual(["Team working ·", "Team working ·", "Team working ·", "Team working ·", "Working ·"]));
  // Both leads take a turn of their own while Endpoint examples works beneath them.
  await mock("/state?topic=t11&state=running");
  await mock("/state?topic=t13&state=running");
  await waitFor(() => expect(marks()).toEqual(["Working ·", "Working ·", "Working ·", "Working ·", "Working ·"]));
  // It ends: API reference lead works alone, Docs lead has it at work beneath it.
  await mock("/state?topic=t14&state=idle");
  await waitFor(() => expect(marks()).toEqual(["Working ·", "Working", "Working ·", "Working ·", "Working ·"]));
  await mock("/state?topic=t13&state=idle");
  await waitFor(() => expect(marks()).toEqual(["Working", "Ready", "Working", "Working", "Working"]));
  // One that asks keeps its sign while its team works.
  await mock("/state?topic=t14&state=running");
  await mock("/state?topic=t11&state=question");
  await waitFor(() => expect(store.state.topics.t11.state).toBe("question"));
  await waitFor(() => expect(ring(byTitle("Docs lead")).querySelector(".state-dot__core")).toBeNull());
});

test("folding a manager hides its whole subtree, folding a sub-manager only its own team", async () => {
  const { user } = await openApp();
  const docs = () => group("docs-site");
  const sub = () => one(docs(), "API reference lead");
  const lead = () => one(docs(), "Docs lead");
  await user.click(await waitFor(() => within(sub()).getByRole("button", { name: "Hide 2 agents" })));
  await waitFor(() => expect(titled(docs(), "Endpoint examples")).toHaveLength(0));
  expect(titled(docs(), "Error codes table")).toHaveLength(0);
  expect(one(docs(), "Changelog sweep")).toHaveClass("row--member");
  expect(sub().querySelector(".team-fold")).toHaveAttribute("title", "Show 2 agents");
  // The manager above hides everything beneath it, and counts it all.
  await user.click(within(lead()).getByRole("button", { name: "Hide 4 agents" }));
  await waitFor(() => expect(memberRows(docs())).toHaveLength(0));
  expect(lead().querySelector(".team-fold")).toHaveAttribute("title", "Show 4 agents");
  // Unfolded again, the sub-manager's own fold still holds.
  await user.click(within(lead()).getByRole("button", { name: "Show 4 agents" }));
  await waitFor(() => expect(one(docs(), "API reference lead")).toHaveClass("row--member"));
  expect(titled(docs(), "Endpoint examples")).toHaveLength(0);
  await user.click(within(sub()).getByRole("button", { name: "Show 2 agents" }));
  await waitFor(() => expect(one(docs(), "Endpoint examples")).toHaveAttribute("data-depth", "2"));
});

test("a sub-manager leaves its team keeping its own, and a manager never joins a team beneath it", async () => {
  // Every row of a project shows, as the HUD manager's team joins docs-site.
  const { user } = await openApp("#/", { prefs: { projectLimit: "0" } });
  const docs = () => group("docs-site");
  // A manager joins another's team: the HUD manager and its team go beneath Docs lead.
  await selectAgents(user);
  await check(user, "Docs lead");
  await user.click(barButton("Add to manager…"));
  await waitFor(() => expect(all(".project-option", addDialog()).length).toBeGreaterThan(0));
  // Nothing in its own team, at any depth, can take it.
  for (const title of ["Docs lead", "API reference lead", "Endpoint examples", "Error codes table", "Changelog sweep", "Master"]) expect(choice(title)).toHaveLength(0);
  await user.click(within(addDialog()).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add to manager" })).toBeNull());
  await check(user, "Docs lead");
  await check(user, "Fix the HUD resize");
  await user.click(barButton("Add to manager…"));
  await user.click(await waitFor(() => choice("Docs lead")[0] ?? Promise.reject(new Error("no Docs lead"))));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Added to Docs lead's team$/));
  await waitFor(() => expect(one(docs(), "Fix the HUD resize")).toHaveAttribute("data-depth", "1"));
  expect(one(docs(), "Web client parity")).toHaveAttribute("data-depth", "2");
  // A sub-manager's menu offers leaving its team, never dissolving its own.
  await rightClick(user, one(docs(), "API reference lead"));
  await screen.findByRole("menuitem", { name: "Remove from Docs lead's team" });
  expect(screen.queryByRole("menuitem", { name: "Stop managing" })).toBeNull();
  await user.click(screen.getByRole("menuitem", { name: "Remove from Docs lead's team" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Removed from Docs lead's team$/));
  await waitFor(() => expect(one(docs(), "API reference lead")).not.toHaveClass("row--member"));
  expect(managerTag(one(docs(), "API reference lead"))).toHaveAccessibleName("Hide 2 agents");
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
  expect(within(bar()!).queryByRole("button", { name: "Remove from manager" })).toBeNull();
  await user.click(barButton("New manager"));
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
  await user.click(dialog().getByRole("button", { name: /^Start the manager in / }));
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
  await user.click(barButton("Add to manager…"));
  const choices = () => all(".project-option", addDialog());
  // Managers first; never the Master or the chosen. A member of a team may manage one.
  await waitFor(() => expect(choices()[0]).toHaveTextContent("Fix the HUD resize"));
  expect(choices()[0]).toHaveTextContent("manages 2 agents");
  for (const title of ["Master", "Checkout copy"]) expect(choices().filter((c) => c.textContent?.includes(title))).toHaveLength(0);
  expect(choices().filter((c) => c.textContent?.includes("Web client parity"))).toHaveLength(1);
  await user.click(choice("Fix the HUD resize")[0]);
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add to manager" })).toBeNull());
  await waitFor(() => expect(toast()).toHaveTextContent(/^Added to Fix the HUD resize's team$/));
  expect(bar()).toBeNull();
  // It shows beneath its manager, and is left out of its own project's sidebar list.
  await waitFor(() => expect(one(group("vendetta"), "Checkout copy")).toHaveClass("row--member"));
  expect(titled(group("acme-art.shop"), "Checkout copy")).toHaveLength(0);
  expect(byTitle("Fix the HUD resize").querySelector(`.team-fold[title="Hide 3 agents"]`)).not.toBeNull();
  // A manager that was not told still has its new member.
  await mock(`/fail?request=notice&message=${encodeURIComponent("It is waiting on an approval")}`);
  await selectAgents(user);
  await check(user, "Product photos");
  await user.click(barButton("Add to manager…"));
  await user.click(await waitFor(() => choice("Fix the HUD resize")[0] ?? Promise.reject(new Error("no choice"))));
  await waitFor(() => expect(document.querySelector(".toast--warning")).toHaveTextContent("was not told: It is waiting on an approval"));
  await waitFor(() => expect(byTitle("Fix the HUD resize").querySelector(`.team-fold[title="Hide 4 agents"]`)).not.toBeNull());
});

test("removes agents from their manager, and confirms before dissolving a team", async () => {
  const { user } = await openApp();
  // A member's own menu.
  await rightClick(user, byTitle("Resumed audit"));
  await user.click(await screen.findByRole("menuitem", { name: "Remove from Fix the HUD resize's team" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Removed from Fix the HUD resize's team$/));
  await waitFor(() => expect(byTitle("Resumed audit")).not.toHaveClass("row--member"));
  await waitFor(() => expect(byTitle("Fix the HUD resize").querySelector(`.team-fold[title="Hide 1 agent"]`)).not.toBeNull());
  // A selection with a manager: it may join a team, and its team ends only once confirmed.
  await selectAgents(user);
  await check(user, "Fix the HUD resize");
  await waitFor(() => expect(barButton("New manager")).toBeEnabled());
  expect(barButton("Add to manager…")).toBeEnabled();
  await user.click(barButton("Remove from manager"));
  const name = "Stop managing Fix the HUD resize's team?";
  const confirm = () => within(screen.getByRole("dialog", { name }));
  await waitFor(() => expect(all(".confirm__items li", screen.getByRole("dialog", { name })).map((li) => li.textContent?.trim())).toEqual(["Fix the HUD resize: 1 agent"]));
  await user.click(confirm().getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name })).toBeNull());
  expect(byTitle("Web client parity")).toHaveClass("row--member");
  await user.click(barButton("Remove from manager"));
  await user.click(await waitFor(() => confirm().getByRole("button", { name: "Stop managing" })));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Stopped managing$/));
  await waitFor(() => expect(memberRows(group("vendetta"))).toHaveLength(0));
  await waitFor(() => expect(managerTag(byTitle("Fix the HUD resize"))).toBeNull());
  expect(bar()).toBeNull();
});

test("stops a manager managing from its menu, once confirmed", async () => {
  const { user } = await openApp();
  await rightClick(user, byTitle("Fix the HUD resize"));
  await user.click(await screen.findByRole("menuitem", { name: "Stop managing…" }));
  const confirm = await screen.findByRole("dialog", { name: "Stop managing Fix the HUD resize's team?" });
  expect(confirm).toHaveTextContent("2 agents leave the team");
  await user.click(within(confirm).getByRole("button", { name: "Stop managing" }));
  await waitFor(() => expect(toast()).toHaveTextContent(/^Stopped managing$/));
  await waitFor(() => expect(memberRows(group("vendetta"))).toHaveLength(0));
  // The Master's menu never offers it.
  await rightClick(user, byTitle("Master"));
  await waitFor(() => expect(screen.getAllByRole("menuitem").length).toBeGreaterThan(0));
  expect(screen.queryByRole("menuitem", { name: "Stop managing" })).toBeNull();
  expect(screen.queryByRole("menuitem", { name: /^Remove from / })).toBeNull();
});

test("selects a range with Shift, and Escape stops selecting", async () => {
  const { user } = await openApp();
  await selectAgents(user);
  await check(user, "Release notes");
  await user.keyboard("{Shift>}");
  await check(user, "Fix the HUD resize");
  await user.keyboard("{/Shift}");
  // Every row between them: the manager listed above Release notes, and its two members beneath it.
  await waitFor(() => expect(bar()).toHaveTextContent("4 selected"));
  await check(user, "Fix the HUD resize");
  await waitFor(() => expect(bar()).toHaveTextContent("3 selected"));
  await user.keyboard("{Escape}");
  await waitFor(() => expect(bar()).toBeNull());
  expect(within(sidebar()).queryAllByRole("checkbox")).toHaveLength(0);
  // Rows open their chats again.
  await openTitled(user, "Release notes");
  await screen.findByRole("main", { name: "Release notes" });
});

const newChat = () => within(screen.getByRole("dialog", { name: /^New (agent|manager)$/ }));

async function asManager(user: User) {
  await user.click(newChat().getByRole("button", { name: "Type: Agent" }));
  await user.click(await screen.findByRole("menuitemradio", { name: /^Manager/ }));
}

test("chooses an agent or a manager in the new-agent flow, a manager starting only when asked", async () => {
  const { user } = await openApp();
  await newAgent(user);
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
  await user.click(newChat().getByRole("button", { name: "Start the manager in dot" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^New (agent|manager)$/ })).toBeNull());
  await waitFor(() => expect(document.querySelector(".chat .start .start__title")).toHaveTextContent(/^The manager didn't start$/));
  expect(within(document.querySelector<HTMLElement>(".chat .start")!).getByRole("button", { name: "Retry" })).toBeInTheDocument();
  const manager = all(".row", group("dot")).find((r) => r.textContent?.includes("New manager"))!;
  expect(manager.querySelector(`.state-dot[aria-label="Ended"]`)).not.toBeNull();
});

type Scope = () => ReturnType<typeof within>;
const openMenu = async (user: User, scope: Scope, name: string) => {
  await user.click(await scope().findByRole("button", { name: new RegExp(`^${name}: `) }));
  return screen.findAllByRole("menuitemradio");
};

/** What a choice's menu offers and the one that is on; the menu closes again. */
async function offered(user: User, scope: Scope, name: string) {
  const items = await openMenu(user, scope, name);
  const read = { options: items.map((i) => i.textContent), on: items.find((i) => i.getAttribute("aria-checked") === "true")?.textContent };
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
  return read;
}

/** Picks from a choice's menu. */
async function choose(user: User, scope: Scope, name: string, option: string) {
  await openMenu(user, scope, name);
  await user.click(screen.getByRole("menuitemradio", { name: option }));
  await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
}

/** On the new chat screen: picks a provider from its chip. */
async function pickProvider(user: User, name: string | RegExp) {
  await user.click(newChat().getByRole("button", { name: /^Harness: / }));
  await user.click(await screen.findByRole("menuitemradio", { name }));
}

/** On the new chat screen: picks a project from its menu. */
async function pickProject(user: User, name: string) {
  await user.click(newChat().getByRole("button", { name: /^Project: / }));
  await user.type(await newChat().findByRole("textbox", { name: "Find a project" }), name);
  await user.click(await newChat().findByRole("option", { name: new RegExp(`^${name}`) }));
}

test("starts an agent on a model and effort of its provider's, sending what it shows", async () => {
  const { user } = await openApp();
  await newAgent(user);
  await screen.findByRole("dialog", { name: "New agent" });
  // The server's default provider, Claude, suggests its models.
  expect(await offered(user, newChat, "Model")).toEqual({ options: ["Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"], on: "Opus 5.5" });
  expect(await offered(user, newChat, "Effort")).toEqual({ options: ["low", "medium", "high", "xhigh", "max"], on: "medium" });
  // Another model starts at an effort of its own.
  await choose(user, newChat, "Model", "Fable 5.2");
  expect((await offered(user, newChat, "Effort")).on).toBe("high");
  // A provider keeps only what it has: an effort it takes, never another's model.
  await choose(user, newChat, "Effort", "high");
  await choose(user, newChat, "Model", "Opus 5.5");
  expect(newChat().getByRole("button", { name: "Model: Opus 5.5" })).toBeInTheDocument();
  expect(newChat().getByRole("button", { name: "Effort: high" })).toBeInTheDocument();
  await pickProvider(user, "Codex");
  expect(await offered(user, newChat, "Model")).toEqual({ options: ["GPT-5.5", "GPT-5.5 mini", "Other…"], on: "GPT-5.5" });
  expect(await offered(user, newChat, "Effort")).toEqual({ options: ["minimal", "low", "medium", "high", "xhigh"], on: "high" });
  await pickProvider(user, "OMP");
  expect((await offered(user, newChat, "Effort")).on).toBe("high");
  await choose(user, newChat, "Effort", "max");
  await pickProvider(user, "Codex");
  expect((await offered(user, newChat, "Effort")).on).toBe("medium");
  // OpenCode takes neither.
  await pickProvider(user, "OpenCode");
  expect(newChat().queryByRole("button", { name: /^(Model|Effort): / })).toBeNull();
  // Any other model can be typed, as one word.
  await pickProvider(user, "Claude");
  await user.type(newChat().getByRole("textbox", { name: "First message" }), "Sort the dotfiles");
  await choose(user, newChat, "Model", "Other…");
  const model = await waitFor(() => newChat().getByLabelText("Model name"));
  await waitFor(() => expect(model).toHaveFocus());
  await user.type(model, "two words");
  await waitFor(() => expect(newChat().getByText("A model name is one word.")).toBeInTheDocument());
  expect(newChat().getByRole("button", { name: /^Start the (agent|manager) in / })).toBeDisabled();
  await choose(user, newChat, "Effort", "xhigh");
  await user.clear(model);
  await user.type(model, "claude-opus-4-1");
  await pickProject(user, "dot");
  await user.click(newChat().getByRole("button", { name: "Start the agent in dot" }));
  await poll(launched, (l) => expect(l).toEqual([{ project_id: recordId("dot"), place: "host", provider: "claude", model: "claude-opus-4-1", effort: "xhigh", login: { provider: "claude", source: "own" }, placement: "tmux", prompt: "Sort the dotfiles" }]));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: /^New (agent|manager)$/ })).toBeNull());
  // Left on its defaults, it sends what it shows.
  await newAgent(user);
  await screen.findByRole("dialog", { name: "New agent" });
  expect((await offered(user, newChat, "Model")).on).toBe("Opus 5.5");
  await pickProvider(user, /^Default/);
  await pickProject(user, "dot");
  await user.type(newChat().getByRole("textbox", { name: "First message" }), "Again");
  await user.click(newChat().getByRole("button", { name: "Start the agent in dot" }));
  await poll(async () => (await launched()).length, (n) => expect(n).toBe(2));
  expect((await launched())[1]).toEqual({ project_id: recordId("dot"), place: "host", login: { provider: "claude", source: "own" }, placement: "tmux", model: "claude-opus-5-5", effort: "medium", prompt: "Again" });
});

test("starts a manager on a model and effort, and its team's, sending only the team parts set", async () => {
  const { user } = await openApp();
  await newAgent(user);
  await screen.findByRole("dialog", { name: "New agent" });
  expect(newChat().queryByRole("button", { name: /^Team model: / })).toBeNull();
  await asManager(user);
  // Default is the config's team choice, named where it has one.
  expect(await offered(user, newChat, "Team model")).toEqual({ options: ["Default (sonnet)", "Opus 5.5", "Fable 5.2", "Sonnet 5.5", "Haiku 5.5", "Fable 5.2 (1M context)", "Other…"], on: "Default (sonnet)" });
  expect(await offered(user, newChat, "Team effort")).toEqual({ options: ["Default (high)", "low", "medium", "high", "xhigh", "max"], on: "Default (high)" });
  await pickProvider(user, "Codex");
  expect(await offered(user, newChat, "Team model")).toEqual({ options: ["Default (GPT-5.5)", "GPT-5.5", "GPT-5.5 mini", "Other…"], on: "Default (GPT-5.5)" });
  expect((await offered(user, newChat, "Team effort")).options[0]).toBe("Default (medium)");
  await pickProvider(user, "Claude");
  await choose(user, newChat, "Model", "Haiku 5.5");
  await choose(user, newChat, "Effort", "low");
  await user.type(newChat().getByRole("textbox", { name: "Request" }), "Tidy the dotfiles");
  // Its team runs on a typed model, checked as its own is, and the config's effort.
  await choose(user, newChat, "Team model", "Other…");
  const teamModel = await waitFor(() => newChat().getByLabelText("Team model name"));
  await waitFor(() => expect(teamModel).toHaveFocus());
  await user.type(teamModel, "two words");
  await waitFor(() => expect(newChat().getByText("A model name is one word.")).toBeInTheDocument());
  expect(newChat().getByRole("button", { name: /^Start the manager in / })).toBeDisabled();
  await user.clear(teamModel);
  await user.type(teamModel, "claude-opus-4-1");
  await pickProject(user, "dot");
  await user.click(newChat().getByRole("button", { name: "Start the manager in dot" }));
  await screen.findByRole("main", { name: "New claude manager" });
  expect(await launched()).toEqual([{ project_id: recordId("dot"), place: "host", provider: "claude", model: "claude-haiku-5-5", effort: "low", login: { provider: "claude", source: "own" }, placement: "tmux", manager: true, task: "Tidy the dotfiles", team: { claude: { model: "claude-opus-4-1" } } }]);
  // Its chat shows what its team runs on.
  await openTitled(user, "New claude manager");
  await user.click(await waitFor(() => chatTitle("New claude manager")));
  await user.click(await screen.findByRole("menuitem", { name: "Team model & effort…" }));
  await screen.findByRole("dialog", { name: "Team model & effort" });
  const teamDialog = () => screen.getByRole("dialog", { name: "Team model & effort" });
  await waitFor(() => expect(within(teamDialog()).getByLabelText("Claude model name")).toHaveValue("claude-opus-4-1"));
  expect((await offered(user, () => within(teamDialog()), "Claude effort")).on).toBe("Default (high)");
  await user.click(within(teamDialog()).getByRole("button", { name: "Close" }));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Team model & effort" })).toBeNull());
  // Left on the config's, it sends no team.
  await newAgent(user);
  await screen.findByRole("dialog", { name: "New agent" });
  await asManager(user);
  await pickProvider(user, "Codex");
  await choose(user, newChat, "Team effort", "high");
  await choose(user, newChat, "Team effort", "Default (medium)");
  await pickProject(user, "dot");
  await user.type(newChat().getByRole("textbox", { name: "Request" }), "Again");
  await user.click(newChat().getByRole("button", { name: "Start the manager in dot" }));
  await poll(async () => (await launched()).length, (n) => expect(n).toBe(2));
  expect((await launched())[1]).toEqual({ project_id: recordId("dot"), place: "host", provider: "codex", model: "gpt-5.5", effort: "medium", login: { provider: "codex", source: "own" }, manager: true, task: "Again" });
});

test("finds a project by name or folder from the keyboard, most recently used first", async () => {
  const { user } = await openApp();
  await newAgent(user);
  await screen.findByRole("dialog", { name: "New agent" });
  const button = () => newChat().getByRole("button", { name: /^Project: / });
  await user.click(button());
  const find = () => newChat().queryByRole("textbox", { name: "Find a project" });
  await waitFor(() => expect(find()).toHaveFocus());
  const dialogEl = () => screen.getByRole("dialog", { name: "New agent" });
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

test("a sandbox agent names its sandbox in its row, chat and history, and says why while the sandbox takes no input", async () => {
  const { user } = await openApp("#/");
  const sandbox = (scope: ParentNode | undefined) => scope?.querySelector<HTMLElement>(".place__part.is-sandbox") ?? null;
  // Local agents have none.
  expect(sandbox(byTitle("Checkout copy"))).toBeNull();
  // Its project's header marks the sandbox, and its row names it; the row says so while it is down.
  await waitFor(() => expect(within(group("groceries").querySelector<HTMLElement>(".project")!).getByRole("img", { name: "Sandbox groceries" })).toBeInTheDocument());
  expect(sandbox(byTitle("Pantry sync"))).toHaveTextContent(/^groceries$/);
  expect(within(sandbox(byTitle("Pantry sync"))!).getByLabelText("Sandbox")).toBeInTheDocument();
  await mock("/sandbox?name=groceries&state=unreachable");
  await waitFor(() => expect(sandbox(byTitle("Pantry sync"))).toHaveTextContent(/^groceries unreachable$/));
  expect(sandbox(byTitle("Pantry sync"))).toHaveClass("is-down");
  await mock("/sandbox?name=groceries&state=running");
  await waitFor(() => expect(sandbox(byTitle("Pantry sync"))).toHaveTextContent(/^groceries$/));
  expect(sandbox(byTitle("Pantry sync"))).not.toHaveClass("is-down");
  // A stopped sandbox's conversation is exited, and says so.
  await showHistory(user);
  const historyRow = (text: string) => all(".sidebar .row--history").find((r) => r.textContent?.includes(text));
  await waitFor(() => expect(sandbox(historyRow("Watering plan"))).toHaveTextContent(/^garden stopped$/));
  expect(sandbox(historyRow("Watering plan"))).toHaveClass("is-down");
  await mock("/sandbox?name=groceries&state=unreachable");
  await waitFor(() => expect(sandbox(historyRow("Pantry sync"))).toHaveTextContent(/^groceries unreachable$/));
  go("#/topic/t9");
  const head = () => screen.getByRole("main", { name: "Pantry sync" }).querySelector<HTMLElement>(".chat__head")!;
  await waitFor(() => expect(sandbox(head())).toHaveTextContent(/^groceries unreachable$/));
  expect(strip()).toHaveTextContent("groceries is unreachable");
  await mock("/sandbox?name=groceries&state=running");
  await waitFor(() => expect(sandbox(head())).toHaveTextContent(/^groceries$/));
});

test("a sandbox refusal shows the worker's sentence where it was asked, never as something to retry", async () => {
  const { user } = await openApp("#/topic/t9");
  // It goes down as the message leaves: a chat that knows takes none.
  await mock(`/fail?request=send&reason=sandbox_stopped&message=${encodeURIComponent("The sandbox groceries is stopped. Resume the conversation to start it.")}`);
  const chat = () => screen.getByRole("main", { name: "Pantry sync" });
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
  // Its harness has an update waiting, which More's badge says.
  await user.click(chat().querySelector<HTMLElement>(".chat__about")!);
  await user.click(await screen.findByRole("menuitem", { name: "Keep" }));
  await waitFor(() => expect(toast()).toHaveTextContent(new RegExp(`^${sentence.replace(/[.;]/g, "\\$&")}$`)));
});

test("Team model & effort says so when Vendetta lists no providers, and Try again reads them", async () => {
  const { user } = await openApp("#/", { before: () => mock("/fail?request=agents.options&message=Busy") });
  await openTitled(user, "Fix the HUD resize");
  await user.click(await waitFor(() => chatTitle("Fix the HUD resize")));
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
  const header = screen.getByRole("main", { name: "Web client parity" }).querySelector<HTMLElement>(".chat__head .place")!;
  await waitFor(() => expect(within(header).getByRole("img", { name: "Claude" })).toHaveAttribute("data-provider", "claude"));
  await newAgent(user);
  const chip = () => newChat().getByRole("button", { name: /^Harness: / });
  // The server's default, Claude, leads the chip by its mark; its name stays the chip's.
  await waitFor(() => expect(all("[data-provider=claude] img:not(.is-dark)", chip())).toHaveLength(1));
  expect(chip()).toHaveAccessibleName("Harness: Claude");
  await user.click(chip());
  const codex = () => screen.getByRole("menuitemradio", { name: "Codex" });
  await waitFor(() => expect(all("[data-provider=codex] img:not(.is-dark)", codex())).toHaveLength(1));
  await user.click(codex());
  await waitFor(() => expect(all("[data-provider=codex]", chip())).toHaveLength(1));
});

test("a member's row menu opens its manager", async () => {
  const { user } = await openApp("#/");
  await showHistory(user);
  const hist = (title: string) => all(".row--history").find((r) => r.querySelector(".row__title")?.textContent === title);
  await rightClick(user, await waitFor(() => hist("Web client parity") ?? Promise.reject(new Error("no row"))));
  const menu = await screen.findByRole("menu");
  expect(within(menu).getAllByRole("menuitem")[1]).toHaveTextContent(/^Open manager$/);
  await user.click(within(menu).getByRole("menuitem", { name: "Open manager" }));
  await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t2$/));
  // A project page's own menu has it too, where the row is away from its manager: in its own project.
  await user.click(screen.getByRole("button", { name: "Back to chats" }));
  await openProjectPage(user, "acme-art.shop");
  const alone = await waitFor(() => one(main("acme-art.shop").getByRole("region", { name: "Agents" }), "Changelog sweep"));
  await rightClick(user, alone);
  expect(within(await screen.findByRole("menu")).getByRole("menuitem", { name: "Open manager" })).toBeInTheDocument();
});
