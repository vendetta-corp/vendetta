// The web client against the mock endpoint: project files.
import { expect, test } from "vitest";
import { agentsSent, all, mock, openApp, poll, reloadApp, screen, waitFor, within } from "../test/app";

const open = (route = "#/", prefs: Record<string, string> = {}) => openApp(route, { prefs });

const $ = <T extends HTMLElement = HTMLElement>(selector: string, root: ParentNode = document) => root.querySelector<T>(selector);
const must = <T extends HTMLElement = HTMLElement>(selector: string, root: ParentNode = document) => {
  const found = $<T>(selector, root);
  if (!found) throw new Error(`no ${selector}`);
  return found;
};
const norm = (el: Element | null | undefined) => (el?.textContent ?? "").replace(/\s+/g, " ").trim();
const texts = (selector: string, root: ParentNode = document) => all(selector, root).map(norm);

/** A project's vendetta.toml on its page, by its folder. */
const fileCard = (folder: string) => screen.getByRole("region", { name: `vendetta.toml in ${folder}` });

/** A declared agent's row, by its id in the file. */
const declaredRow = (root: HTMLElement, id: string) => must(`.declared-row[data-declared="${id}"]`, root);

/** The first `.row` under `root` whose text has `text`. */
const rowWith = (root: ParentNode, text: string | RegExp, selector = ".row") => {
  const found = all(selector, root).find((r) => (typeof text === "string" ? (r.textContent ?? "").includes(text) : text.test(r.textContent ?? "")));
  if (!found) throw new Error(`no ${selector} with ${text}`);
  return found;
};

/** The projects view's row of a project. */
const projectRow = (name: string) => {
  const found = all(".sidebar .project-row").find((r) => $(".row__title", r)?.textContent?.trim() === name);
  if (!found) throw new Error(`no project row ${name}`);
  return found;
};

const toast = () => must(".toast");

async function projectsLayout(user: Awaited<ReturnType<typeof open>>["user"]) {
  await user.click(within(await screen.findByRole("radiogroup", { name: "Layout" })).getByRole("radio", { name: "Projects" }));
}

test("places a declared agent no chat shows among the project's agents, in its declared team, and approves it; the file card keeps what waits", async () => {
  const approved = agentsSent("approve_project_item");
  const { user } = await open("#/project/billing");
  const card = () => fileCard("~/billing");
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("Trusted"));
  const main = () => screen.getByRole("main", { name: "billing" });
  const agents = () => within(main()).getByRole("region", { name: "Agents" });
  await waitFor(() =>
    expect(all(".row", agents()).map((r) => `${r.dataset.depth ?? 0}${r.dataset.declared ?? ($(".row__title", r)?.textContent ?? "")}`)).toEqual([
      "0Invoice export",
      "0Billing lead",
      "1Ledger tests",
      "1Invoice API",
      "1docs",
    ]),
  );
  expect(within(main()).queryByRole("region", { name: "Exited" })).toBeNull();
  expect(must(".declared-mark", rowWith(agents(), "Invoice API"))).toHaveTextContent("paused");
  expect($(".declared-row", card())).toBeNull();
  expect(all(".project-file__pending", card())).toHaveLength(2);
  await user.click(within(declaredRow(agents(), "docs")).getByRole("button", { name: "Approve" }));
  const confirm = await screen.findByRole("dialog", { name: "Approve docs?" });
  await waitFor(() => expect(texts("li", confirm)).toEqual(["Agent API docs: omp · low · in Billing lead's team"]));
  await user.click(within(confirm).getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(toast()).toHaveTextContent("Approved docs"));
  expect([...approved]).toEqual([{ folder: "/home/demo/billing", kind: "agent", id: "docs", hash: "billing-1" }]);
  await waitFor(() => expect(within(agents()).queryAllByRole("button", { name: "Approve" })).toHaveLength(0));
  await user.click(within(rowWith(card(), "weekly-deps", ".project-file__pending")).getByRole("button", { name: "Approve" }));
  const schedule = await screen.findByRole("dialog", { name: "Approve weekly-deps?" });
  await waitFor(() => expect(texts("li", schedule)).toEqual(["Schedule weekly-deps: cron 0 9 * * 1 (Europe/Athens) · same agent each run · codex · in /home/demo/billing/backend"]));
  await user.click(within(schedule).getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(all(".project-file__pending", card())).toHaveLength(0));
  expect(approved.at(-1)).toEqual({ folder: "/home/demo/billing", kind: "schedule", id: "weekly-deps", hash: "billing-1" });
});

test("trusts a project's file with the hash it showed, and rereads it when the file changed since", async () => {
  const trusts = agentsSent("trust_project");
  const { user, store } = await open("#/project/peak-coach");
  const card = () => fileCard("~/peak-coach");
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("Waiting for trust"));
  expect(card()).toHaveTextContent("Nothing in it runs until you trust this project.");
  const agents = () => within(screen.getByRole("main", { name: "peak-coach" })).getByRole("region", { name: "Agents" });
  await waitFor(() => expect(declaredRow(agents(), "meals")).toHaveAttribute("data-depth", "1"));
  expect(declaredRow(agents(), "coach")).toHaveTextContent("Not trusted");
  await mock("/project-file?folder=/home/demo/peak-coach&hash=coach-2");
  await user.click(within(card()).getByRole("button", { name: "Trust" }));
  const dialog = await screen.findByRole("dialog", { name: "Trust peak-coach?" });
  await waitFor(() =>
    expect(texts("li", dialog)).toEqual([
      "Agent Coach: claude · opus · medium · manages a team",
      "Agent Meal planner: codex · in Coach's team",
      "Schedule morning-plan: cron 30 7 * * * (Europe/Athens) · prompts coach",
    ]),
  );
  await user.click(within(dialog).getByRole("button", { name: "Trust project" }));
  await waitFor(() => expect(toast()).toHaveTextContent("vendetta.toml changed since it was shown. Look at it again."));
  expect(norm(must(".project-file__state", card()))).toBe("Waiting for trust");
  await poll(() => trusts.length, (n) => expect(n).toBe(1));
  // The reread is in.
  await poll(() => store.projectFiles?.find((f) => f.folder === "/home/demo/peak-coach")?.hash, (hash) => expect(hash).toBe("coach-2"));
  await waitFor(() => expect(within(card()).getByRole("button", { name: "Trust" })).toBeEnabled());
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Trust peak-coach?" })).toBeNull());
  await user.click(within(card()).getByRole("button", { name: "Trust" }));
  const again = await screen.findByRole("dialog", { name: "Trust peak-coach?" });
  await waitFor(() => expect(within(again).getByRole("button", { name: "Trust project" })).toBeEnabled());
  await user.click(within(again).getByRole("button", { name: "Trust project" }));
  await poll(() => trusts.length, (n) => expect(n).toBe(2));
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("Trusted"));
  expect(trusts.map((t) => t.hash)).toEqual(["coach-1", "coach-2"]);
  expect(trusts[1]).toEqual({ folder: "/home/demo/peak-coach", trusted: true, hash: "coach-2" });
  await waitFor(() => rowWith(agents(), "Coach"));
  await waitFor(() => expect(within(card()).getByRole("button", { name: "Untrust" })).toBeEnabled());
  await user.click(within(card()).getByRole("button", { name: "Untrust" }));
  await waitFor(() => expect(screen.getByRole("dialog", { name: "Stop trusting peak-coach?" })).toHaveTextContent("its agents keep running as ordinary agents"));
});

test("says which projects' files need the owner, in the projects view and the overview, and shows why a file is invalid", async () => {
  let { user } = await open();
  await projectsLayout(user);
  await waitFor(() => expect(norm(must(".file-need", projectRow("peak-coach")))).toBe("trust?"));
  expect(norm(must(".file-need", projectRow("billing")))).toBe("approve?");
  expect(norm(must(".file-need", projectRow("recipes")))).toBe("toml invalid");
  expect(must(".file-need", projectRow("recipes"))).toHaveClass("is-alarm");
  expect($(".file-need", projectRow("vendetta"))).toBeNull();
  await open("#/project/recipes");
  const card = () => fileCard("~/recipes");
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("Invalid"));
  expect(norm(must(".project-file__error", card()))).toBe("agents.cook: unknown key `nmae`");
  expect(card()).toHaveTextContent("Nothing changed from it");
  ({ user } = await open("#/p/dashboard/overview"));
  const files = () => all('a[href^="#/project/"]', within(screen.getByRole("main", { name: "Overview" })).getByRole("list", { name: "Notices" }));
  await waitFor(() => expect(files()).toHaveLength(6));
  const file = (name: string) => files().find((a) => a.textContent?.includes(name))!;
  expect(file("api")).toHaveTextContent("2 added to vendetta.toml wait for your approval");
  expect(file("peak-coach")).toHaveTextContent("waits for you to trust its folder");
  expect(file("billing")).toHaveTextContent("2 added to vendetta.toml wait for your approval");
  await user.click(file("recipes"));
  await screen.findByRole("main", { name: "recipes" });
});

test("a declared agent's menu offers no rename or leaving its team, pauses instead of stopping, and starts it again", async () => {
  const started = agentsSent("start_declared");
  const { user } = await open("#/project/billing");
  const main = () => screen.getByRole("main", { name: "billing" });
  const lead = () => {
    const found = all(".row:not(.declared-row)", main()).find((r) => $(".row__title", r)?.textContent?.trim() === "Billing lead");
    if (!found) throw new Error("no lead");
    return found;
  };
  await waitFor(() => expect(must(".declared-mark", lead())).toHaveAccessibleName("Declared in vendetta.toml"));
  expect(norm($(".declared-mark", lead()))).toBe("");
  await user.click(within(lead()).getByRole("button", { name: "Actions for Billing lead" }));
  await screen.findByRole("menuitem", { name: "Pause agent" });
  for (const name of ["Rename", "Stop agent", "Stop Managing", "Start agent"]) expect(screen.queryByRole("menuitem", { name })).toBeNull();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menuitem")).toBeNull());
  const failed = () => rowWith(within(main()).getByRole("region", { name: "Agents" }), "Ledger tests", ".row:not(.declared-row)");
  expect(must(".declared-mark", failed())).toHaveTextContent("failed");
  await user.click(within(failed()).getByRole("button", { name: "Actions for Ledger tests" }));
  await screen.findByRole("menuitem", { name: "Start agent" });
  expect(screen.queryByRole("menuitem", { name: /^Remove from / })).toBeNull();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menuitem")).toBeNull());
  await user.click(within(lead()).getByRole("button", { name: "Actions for Billing lead" }));
  await user.click(await screen.findByRole("menuitem", { name: "Pause agent" }));
  const dialog = await screen.findByRole("dialog", { name: "Pause Billing lead?" });
  expect(dialog).toHaveTextContent("it stays stopped until you start it again");
  await user.click(within(dialog).getByRole("button", { name: "Pause agent" }));
  await waitFor(() => expect(must(".declared-mark", lead())).toHaveTextContent("paused"));
  await user.click(must(".row__link", lead()));
  const head = () => must(".chat__head");
  await waitFor(() => expect(must(".declared-mark", head())).toHaveTextContent("paused"));
  await user.click(within(head()).getByRole("button", { name: "Start" }));
  await waitFor(() => expect(toast()).toHaveTextContent("Starting Billing lead"));
  expect([...started]).toEqual([{ folder: "/home/demo/billing", id: "lead" }]);
  await waitFor(() => expect(norm($(".declared-mark", head()))).toBe(""));
  expect(within(head()).queryByRole("button", { name: "Start" })).toBeNull();
});

test("a schedule from a project's file is marked and read-only: pause and run now, never edit or delete", async () => {
  const { user } = await open("#/schedules/billing");
  const listed = () => rowWith(document, "nightly-review", ".schedule-row");
  await waitFor(() => expect(norm(must(".declared-mark", listed()))).toBe("vendetta.toml"));
  await user.click(listed());
  const detail = () => must(".schedule-detail");
  await waitFor(() => expect(norm(must("h2", detail()))).toBe("nightly-review"));
  expect(detail()).toHaveTextContent("Declared in ~/billing/vendetta.toml");
  expect(detail()).toHaveTextContent("Declared agent lead, while it runs");
  expect(within(detail()).queryByRole("button", { name: "Edit" })).toBeNull();
  expect(within(detail()).queryByRole("button", { name: "Delete" })).toBeNull();
  await user.click(within(detail()).getByRole("switch", { name: "Enabled" }));
  await waitFor(() => expect(toast()).toHaveTextContent("Disabled"));
  await user.click(within(detail()).getByRole("button", { name: "Run now" }));
  await waitFor(() => expect(screen.getByRole("dialog", { name: "Run nightly-review now?" })).toHaveTextContent("only while that agent runs"));
});

test("offers Trust only for an untrusted folder whose file checks, and Untrust only for a trusted folder", async () => {
  await open("#/project/garden");
  const garden = () => fileCard("~/garden");
  await waitFor(() => expect(norm(must(".project-file__state", garden()))).toBe("Untrusted, invalid"));
  expect(must(".project-file__state", garden())).toHaveClass("is-alarm");
  expect(norm(must(".project-file__error", garden()))).toBe("schedules.water: cron needs five fields");
  expect(garden()).toHaveTextContent("Fix the file first: only then can you trust this project.");
  expect(within(garden()).queryByRole("button", { name: "Trust" })).toBeNull();
  expect(within(garden()).queryByRole("button", { name: "Untrust" })).toBeNull();
  await open("#/project/recipes");
  await waitFor(() => within(fileCard("~/recipes")).getByRole("button", { name: "Untrust" }));
  expect(within(fileCard("~/recipes")).queryByRole("button", { name: "Trust" })).toBeNull();
  const { user } = await open("#/project/peak-coach");
  await waitFor(() => within(fileCard("~/peak-coach")).getByRole("button", { name: "Trust" }));
  expect(within(fileCard("~/peak-coach")).queryByRole("button", { name: "Untrust" })).toBeNull();
  await open();
  await projectsLayout(user);
  await waitFor(() => expect(norm(must(".file-need", projectRow("garden")))).toBe("toml invalid"));
  expect(norm(must(".file-need", projectRow("peak-coach")))).toBe("trust?");
});

test("marks a project whose vendetta.toml needs the owner beside its name in the tree and the projects view", async () => {
  const { user } = await open();
  const header = (name: string) => {
    const found = all(".sidebar .project").find((p) => $(".project__name", p)?.textContent?.trim() === name);
    if (!found) throw new Error(`no project ${name}`);
    return found;
  };
  await waitFor(() => expect(norm(must(".file-need", header("peak-coach")))).toBe("trust?"));
  expect(norm(must(".file-need", header("billing")))).toBe("approve?");
  expect($(".file-need", header("vendetta"))).toBeNull();
  await projectsLayout(user);
  await waitFor(() => expect(norm(must(".file-need", projectRow("shop")))).toBe("trust?"));
  expect(must(".file-need", projectRow("recipes"))).toHaveClass("is-alarm");
  expect(must(".row__link", projectRow("shop")).getAttribute("aria-label")).toMatch(/waits for you to trust the project/);
  expect(norm(must(".file-need", projectRow("api")))).toBe("approve?");
  await waitFor(() => expect(texts(".sidebar .project-row .row__title")).toEqual(["Chats", "vendetta", "peak-coach", "groceries", "acme-art.shop", "garden", "docs-site", "billing", "recipes", "shop", "api"]));
});

test("folds a project's vendetta.toml to one line, remembered for its folder, open by default only while it needs the owner", async () => {
  let { user } = await open("#/project/shop");
  const card = () => fileCard("~/shop");
  const fold = () => must(".project-file__fold", card());
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "true"));
  expect(within(card()).getByRole("button", { name: "Trust" })).toBeInTheDocument();
  await user.click(fold());
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "false"));
  expect($(".declared-row", card())).toBeNull();
  expect($(".project-file__folder", card())).toBeNull();
  expect(within(card()).queryByRole("button", { name: "Trust" })).toBeNull();
  expect(must(".project-file__about", card()).textContent).toBe("vendetta.tomlWaiting for trust");
  await reloadApp();
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "false"));
  expect($(".declared-row", card())).toBeNull();
  await open("#/project/billing", { foldedFiles: JSON.stringify({ "/home/demo/shop": true }) });
  await waitFor(() => expect(must(".project-file__fold", fileCard("~/billing"))).toHaveAttribute("aria-expanded", "true"));
  expect(must(".project-file__about", fileCard("~/billing")).textContent).toContain("Trusted· 2 awaiting approval");
  ({ user } = await open("#/project/shop", { foldedFiles: JSON.stringify({ "/home/demo/shop": true }) }));
  await user.click(await waitFor(() => fold()));
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "true"));
  ({ user } = await reloadApp());
  await waitFor(() => expect(fold()).toHaveAttribute("aria-expanded", "true"));
  expect(within(card()).getByRole("button", { name: "Trust" })).toBeInTheDocument();
  ({ user } = await open("#/project/api"));
  const api = () => fileCard("~/api");
  await user.click(within(await waitFor(() => rowWith(api(), "Agent Docs", ".project-file__pending"))).getByRole("button", { name: "Approve" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Approve docs?" })).getByRole("button", { name: "Approve" }));
  await user.click(within(await waitFor(() => rowWith(api(), "weekly-deps", ".project-file__pending"))).getByRole("button", { name: "Approve" }));
  await user.click(within(await screen.findByRole("dialog", { name: "Approve weekly-deps?" })).getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(all(".project-file__pending", api())).toHaveLength(0));
  expect(must(".project-file__fold", api())).toHaveAttribute("aria-expanded", "true");
  await reloadApp();
  await waitFor(() => expect(must(".project-file__fold", api())).toHaveAttribute("aria-expanded", "false"));
  expect(must(".project-file__about", api()).textContent).toBe("vendetta.tomlTrusted");
});

test("opens a project file's details from its header: state, agents, schedules in words, what awaits approval, and its actions", async () => {
  let { user } = await open("#/project/billing");
  const card = () => fileCard("~/billing");
  await user.click(await waitFor(() => must(".project-file__fold", card())));
  expect(screen.queryByRole("dialog")).toBeNull();
  await user.click(must(".project-file__about", card()));
  const info = () => screen.getByRole("dialog", { name: "vendetta.toml in ~/billing" });
  await waitFor(() => expect(must(".file-info__facts", info())).toHaveTextContent("/home/demo/billing"));
  expect(must(".file-info__facts", info())).toHaveTextContent("Trusted · 2 awaiting approval");
  const agents = () => within(info()).getByRole("region", { name: "Agents" });
  await waitFor(() => expect(all("li", agents())).toHaveLength(4));
  expect(must('li[data-declared="lead"]', agents())).toHaveTextContent("claude · opus · high · manages a team");
  expect(must('li[data-declared="tests"]', agents())).toHaveTextContent("Failed: kept exiting");
  expect(must('li[data-declared="tests"]', agents())).toHaveTextContent("in Billing lead's team");
  const schedules = () => within(info()).getByRole("region", { name: "Schedules" });
  expect(must('li[data-schedule="nightly-review"]', schedules())).toHaveTextContent("Daily at 03:00, Europe/Athens (0 3 * * *)");
  expect(must('li[data-schedule="nightly-review"]', schedules())).toHaveTextContent("Prompts declared agent lead, while it runs");
  expect(must('li[data-schedule="weekly-deps"]', schedules())).toHaveTextContent("Mondays at 09:00, Europe/Athens (0 9 * * 1)");
  expect(must('li[data-schedule="weekly-deps"]', schedules())).toHaveTextContent("Codex, the same conversation each run");
  expect(must('li[data-schedule="weekly-deps"]', schedules())).toHaveTextContent("/home/demo/billing/backend");
  expect(info()).toHaveTextContent("The file is edited in the repository, not here.");
  expect(within(info()).getByRole("button", { name: "Untrust" })).toBeInTheDocument();
  await user.click(within(rowWith(within(info()).getByRole("region", { name: "Awaiting approval" }), "API docs", "li")).getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(texts("li", screen.getByRole("dialog", { name: "Approve docs?" }))).toEqual(["Agent API docs: omp · low · in Billing lead's team"]));
  ({ user } = await open("#/project/api"));
  await user.click(await waitFor(() => must(".project-file__about", fileCard("~/api"))));
  await waitFor(() =>
    expect(must('li[data-schedule="weekly-deps"]', screen.getByRole("dialog", { name: "vendetta.toml in ~/api" }))).toHaveTextContent("Mondays at 09:00, UTC (no timezone given) (0 9 * * 1)"),
  );
  ({ user } = await open("#/project/garden"));
  await user.click(await waitFor(() => must(".project-file__about", fileCard("~/garden"))));
  const garden = () => screen.getByRole("dialog", { name: "vendetta.toml in ~/garden" });
  await waitFor(() => expect(within(garden()).getByRole("region", { name: "Error" })).toHaveTextContent("schedules.water: cron needs five fields"));
  expect(garden()).toHaveTextContent("Fix the file first");
  expect(within(garden()).queryByRole("button", { name: "Trust" })).toBeNull();
  ({ user } = await open("#/project/peak-coach"));
  await user.click(await waitFor(() => must(".project-file__about", fileCard("~/peak-coach"))));
  await user.click(within(await screen.findByRole("dialog", { name: "vendetta.toml in ~/peak-coach" })).getByRole("button", { name: "Trust" }));
  await screen.findByRole("dialog", { name: "Trust peak-coach?" });
});
