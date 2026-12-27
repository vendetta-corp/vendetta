// The web client against the mock endpoint: project files.
import { act, render } from "@testing-library/react";
import { expect, test } from "vitest";
import { agentsSent, all, mock, openAbout, openApp, poll, screen, waitFor, within } from "../test/app";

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

/** The file's details, opened from its line. */
const openFile = async (user: { click: (el: Element) => Promise<void> }, folder: string) => {
  await user.click(await waitFor(() => within(fileCard(folder)).getByRole("button")));
  return screen.findByRole("dialog", { name: `vendetta.toml in ${folder}` });
};
const pendingItems = (info: HTMLElement) => within(info).getByRole("region", { name: "Awaiting approval" });

/** A declared agent's row, by its id in the file. */
const declaredRow = (root: HTMLElement, id: string) => must(`.declared-row[data-declared="${id}"]`, root);

/** The first `.row` under `root` whose text has `text`. */
const rowWith = (root: ParentNode, text: string | RegExp, selector = ".row") => {
  const found = all(selector, root).find((r) => (typeof text === "string" ? (r.textContent ?? "").includes(text) : text.test(r.textContent ?? "")));
  if (!found) throw new Error(`no ${selector} with ${text}`);
  return found;
};

const toast = () => must(".toast");
const projectHeader = (name: string) => {
  const found = all(".sidebar .project").find((p) => $(".project__name", p)?.textContent?.trim() === name);
  if (!found) throw new Error(`no project ${name}`);
  return found;
};

test("places a declared agent no chat shows among the project's agents, in its declared team, and approves it; the file's details keep what waits", async () => {
  const approved = agentsSent("approve_project_item");
  const { user } = await open("#/project/billing");
  const card = () => fileCard("~/billing");
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("trusted"));
  const main = () => screen.getByRole("main", { name: "billing" });
  const agents = () => within(main()).getByRole("region", { name: "Agents" });
  await waitFor(() =>
    expect(all(".row", agents()).map((r) => `${r.dataset.depth ?? 0}${r.dataset.declared ?? ($(".row__title", r)?.textContent ?? "")}`)).toEqual([
      "0Billing lead",
      "1Ledger tests",
      "1Invoice API",
      "1docs",
      "0Invoice export",
    ]),
  );
  await waitFor(() => expect(within(main()).queryByRole("region", { name: "Ended" })).toBeNull());
  expect($(".declared-row", card())).toBeNull();
  expect(card()).toHaveTextContent("2 to approve");
  expect(within(declaredRow(agents(), "docs")).getByRole("img", { name: "Declared in vendetta.toml" })).toBeInTheDocument();
  await user.click(within(declaredRow(agents(), "docs")).getByRole("button", { name: "Approve" }));
  const confirm = await screen.findByRole("dialog", { name: "Approve docs?" });
  await waitFor(() => expect(texts("li", confirm)).toEqual(["Agent API docs: omp · low · in Billing lead's team"]));
  await user.click(within(confirm).getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(toast()).toHaveTextContent("Approved docs"));
  expect([...approved]).toEqual([{ folder: "/home/demo/billing", kind: "agent", id: "docs", hash: "billing-1" }]);
  await waitFor(() => expect(within(agents()).queryAllByRole("button", { name: "Approve" })).toHaveLength(0));
  await waitFor(() => expect(card()).toHaveTextContent("1 to approve"));
  await user.click(within(rowWith(pendingItems(await openFile(user, "~/billing")), "weekly-deps", "li")).getByRole("button", { name: "Approve" }));
  const schedule = await screen.findByRole("dialog", { name: "Approve weekly-deps?" });
  await waitFor(() => expect(texts("li", schedule)).toEqual(["Schedule weekly-deps: cron 0 9 * * 1 (Europe/Athens) · same agent each run · codex · in /home/demo/billing/backend"]));
  await user.click(within(schedule).getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(card()).not.toHaveTextContent("to approve"));
  expect(approved.at(-1)).toEqual({ folder: "/home/demo/billing", kind: "schedule", id: "weekly-deps", hash: "billing-1" });
});

test("decides on the file it shows, on the worker that runs it, where two run one in the same folder", async () => {
  const [trusts, starts, approved] = [agentsSent("trust_project"), agentsSent("start_declared"), agentsSent("approve_project_item")];
  const { user, store } = await open("#/project/billing");
  await waitFor(() => expect(store.projectFiles?.some((f) => f.folder === "/home/demo/billing")).toBe(true));
  const billing = store.projectFiles!.find((f) => f.folder === "/home/demo/billing")!;
  const on = (worker: string, ...ids: string[]) => ({
    ...billing,
    worker,
    hash: `${worker}-1`,
    pending: [{ kind: "workflow", id: `rules-${worker}` }],
    agents: ids.map((id) => ({ id, state: "paused" as const, provider: "claude" })),
  });
  act(() => {
    store.projectFiles = [on("arch", "invoices"), on("lab", "receipts", "backend")];
    store.changed();
  });
  const agents = () => within(screen.getByRole("main", { name: "billing" })).getByRole("region", { name: "Agents" });
  await waitFor(() => expect(declaredRow(agents(), "receipts")).toBeVisible());
  await user.click(within(declaredRow(agents(), "receipts")).getByRole("button", { name: "Start" }));
  await waitFor(() => expect(starts.at(-1)).toEqual({ folder: "/home/demo/billing", at: "lab", id: "receipts" }));
  // The chat of another file's agent of that id is not this one's.
  expect(declaredRow(agents(), "backend").querySelector("a")).toBeNull();
  let info = await openFile(user, "~/billing on lab");
  await user.click(within(info).getByRole("button", { name: "Approve" }));
  const approving = await screen.findByRole("dialog", { name: "Approve rules-lab?" });
  expect(approving).toHaveTextContent("~/billing/vendetta.toml on lab since you trusted");
  await user.click(within(approving).getByRole("button", { name: "Approve" }));
  await waitFor(() => expect(approved.at(-1)).toEqual({ folder: "/home/demo/billing", at: "lab", kind: "workflow", id: "rules-lab", hash: "lab-1" }));
  act(() => {
    store.projectFiles = [on("arch", "invoices"), on("lab", "receipts")];
    store.changed();
  });
  info = await openFile(user, "~/billing on lab");
  await user.click(within(info).getByRole("button", { name: "Untrust" }));
  const dialog = await screen.findByRole("dialog", { name: "Stop trusting billing?" });
  expect(dialog).toHaveTextContent("It runs on lab.");
  await user.click(within(dialog).getByRole("button", { name: "Untrust" }));
  await waitFor(() => expect(trusts.at(-1)).toEqual({ folder: "/home/demo/billing", at: "lab", trusted: false, hash: "lab-1" }));
  // A chat's own declaration names its file's worker too.
  await store.startDeclared({ folder: "/home/demo/billing", worker: "arch" }, "invoices");
  expect(starts.at(-1)).toEqual({ folder: "/home/demo/billing", at: "arch", id: "invoices" });
});

test("trusts a project's file with the hash it showed, and rereads it when the file changed since", async () => {
  const trusts = agentsSent("trust_project");
  const { user, store } = await open("#/project/peak-coach");
  const card = () => fileCard("~/peak-coach");
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("Trust…"));
  const agents = () => within(screen.getByRole("main", { name: "peak-coach" })).getByRole("region", { name: "Agents" });
  await waitFor(() => expect(declaredRow(agents(), "meals")).toHaveAttribute("data-depth", "1"));
  expect(declaredRow(agents(), "coach")).toHaveTextContent("Not trusted");
  await mock("/project-file?folder=/home/demo/peak-coach&hash=coach-2");
  const info = await openFile(user, "~/peak-coach");
  expect(info).toHaveTextContent("Nothing in it runs until you trust this project.");
  await user.click(within(info).getByRole("button", { name: "Trust" }));
  const dialog = await screen.findByRole("dialog", { name: "Trust peak-coach?" });
  await waitFor(() =>
    expect(texts("li", dialog)).toEqual([
      "Agent Coach: claude · opus · medium · manages a team",
      "Agent Meal planner: codex · in Coach's team",
      "Schedule morning-plan: cron 30 7 * * * (Europe/Athens) · prompts coach",
      "Workflow review-rules: applies to its agents",
    ]),
  );
  await user.click(within(dialog).getByRole("button", { name: "Trust project" }));
  await waitFor(() => expect(toast()).toHaveTextContent("vendetta.toml changed since it was shown. Look at it again."));
  expect(norm(must(".project-file__state", card()))).toBe("Trust…");
  await poll(() => trusts.length, (n) => expect(n).toBe(1));
  // The reread is in.
  await poll(() => store.projectFiles?.find((f) => f.folder === "/home/demo/peak-coach")?.hash, (hash) => expect(hash).toBe("coach-2"));
  await waitFor(() => expect(screen.queryByRole("dialog", { name: "Trust peak-coach?" })).toBeNull());
  const reread = await openFile(user, "~/peak-coach");
  await waitFor(() => expect(within(reread).getByRole("button", { name: "Trust" })).toBeEnabled());
  await user.click(within(reread).getByRole("button", { name: "Trust" }));
  const again = await screen.findByRole("dialog", { name: "Trust peak-coach?" });
  await waitFor(() => expect(within(again).getByRole("button", { name: "Trust project" })).toBeEnabled());
  await user.click(within(again).getByRole("button", { name: "Trust project" }));
  await poll(() => trusts.length, (n) => expect(n).toBe(2));
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("trusted"));
  expect(trusts.map((t) => t.hash)).toEqual(["coach-1", "coach-2"]);
  expect(trusts[1]).toEqual({ folder: "/home/demo/peak-coach", trusted: true, hash: "coach-2" });
  await waitFor(() => rowWith(agents(), "Coach"));
  const trusted = await openFile(user, "~/peak-coach");
  await waitFor(() => expect(within(trusted).getByRole("button", { name: "Untrust" })).toBeEnabled());
  await user.click(within(trusted).getByRole("button", { name: "Untrust" }));
  await waitFor(() => expect(screen.getByRole("dialog", { name: "Stop trusting peak-coach?" })).toHaveTextContent("its agents keep running as ordinary agents"));
});

test("says which projects' files need the owner, in the tree and the overview, and shows why a file is invalid", async () => {
  let { user } = await open();
  await waitFor(() => expect(norm(must(".file-need", projectHeader("peak-coach")))).toBe("trust?"));
  expect(norm(must(".file-need", projectHeader("billing")))).toBe("approve?");
  expect(norm(must(".file-need", projectHeader("recipes")))).toBe("toml invalid");
  expect(must(".file-need", projectHeader("recipes"))).toHaveClass("is-alarm");
  expect($(".file-need", projectHeader("vendetta"))).toBeNull();
  ({ user } = await open("#/project/recipes"));
  const card = () => fileCard("~/recipes");
  await waitFor(() => expect(norm(must(".project-file__state", card()))).toBe("Invalid"));
  const info = await openFile(user, "~/recipes");
  expect(within(info).getByRole("region", { name: "Error" })).toHaveTextContent("agents.cook: unknown key `nmae`");
  expect(info).toHaveTextContent("Nothing changed from it");
  ({ user } = await open("#/p/dashboard/overview"));
  const files = () => all('a[href^="#/project/"]', within(screen.getByRole("main", { name: "Overview" })).getByRole("list", { name: "Notices" }));
  // Two lines, then the rest at a press.
  await user.click(await within(screen.getByRole("main", { name: "Overview" })).findByRole("button", { name: /^\d+ more$/ }));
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
  await waitFor(() => expect(lead()).toBeInTheDocument());
  await user.click(within(lead()).getByRole("button", { name: "Actions for Billing lead" }));
  await screen.findByRole("menuitem", { name: "Pause agent" });
  for (const name of ["Rename…", "Stop agent", "Stop managing…", "Start"]) expect(screen.queryByRole("menuitem", { name })).toBeNull();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menuitem")).toBeNull());
  const failed = () => rowWith(within(main()).getByRole("region", { name: "Agents" }), "Ledger tests", ".row:not(.declared-row)");
  await user.click(within(failed()).getByRole("button", { name: "Actions for Ledger tests" }));
  await screen.findByRole("menuitem", { name: "Start" });
  expect(screen.queryByRole("menuitem", { name: /^Remove from / })).toBeNull();
  await user.keyboard("{Escape}");
  await waitFor(() => expect(screen.queryByRole("menuitem")).toBeNull());
  await user.click(within(lead()).getByRole("button", { name: "Actions for Billing lead" }));
  await user.click(await screen.findByRole("menuitem", { name: "Pause agent" }));
  const dialog = await screen.findByRole("dialog", { name: "Pause Billing lead?" });
  expect(dialog).toHaveTextContent("it stays stopped until you start it again");
  await user.click(within(dialog).getByRole("button", { name: "Pause agent" }));
  // Its chat's info window says so, and its header starts it again.
  await user.click(must(".row__link", lead()));
  const head = () => must(".chat__head");
  await within(await waitFor(head)).findByRole("button", { name: "Start" });
  expect(await openAbout(user, "Billing lead")).toHaveTextContent("Paused: Start runs it again");
  await user.keyboard("{Escape}");
  await user.click(within(head()).getByRole("button", { name: "Start" }));
  await waitFor(() => expect(toast()).toHaveTextContent("Starting Billing lead"));
  expect([...started]).toEqual([{ folder: "/home/demo/billing", id: "lead" }]);
  await waitFor(() => expect(within(head()).queryByRole("button", { name: "Start" })).toBeNull());
  expect(await openAbout(user, "Billing lead")).toHaveTextContent("Always runs: its project's vendetta.toml declares it");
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
  let { user } = await open("#/project/garden");
  await waitFor(() => expect(norm(must(".project-file__state", fileCard("~/garden")))).toBe("Untrusted, invalid"));
  expect(must(".project-file__state", fileCard("~/garden"))).toHaveClass("is-alarm");
  const garden = await openFile(user, "~/garden");
  expect(within(garden).getByRole("region", { name: "Error" })).toHaveTextContent("schedules.water: cron needs five fields");
  expect(garden).toHaveTextContent("Fix the file first: only then can you trust this project.");
  expect(within(garden).queryByRole("button", { name: "Trust" })).toBeNull();
  expect(within(garden).queryByRole("button", { name: "Untrust" })).toBeNull();
  ({ user } = await open("#/project/recipes"));
  const recipes = await openFile(user, "~/recipes");
  expect(within(recipes).getByRole("button", { name: "Untrust" })).toBeInTheDocument();
  expect(within(recipes).queryByRole("button", { name: "Trust" })).toBeNull();
  ({ user } = await open("#/project/peak-coach"));
  const coach = await openFile(user, "~/peak-coach");
  expect(within(coach).getByRole("button", { name: "Trust" })).toBeInTheDocument();
  expect(within(coach).queryByRole("button", { name: "Untrust" })).toBeNull();
  await open();
  await waitFor(() => expect(norm(must(".file-need", projectHeader("garden")))).toBe("toml invalid"));
  expect(norm(must(".file-need", projectHeader("peak-coach")))).toBe("trust?");
});

test("marks a project whose vendetta.toml needs the owner beside its name in the tree", async () => {
  await open();
  await waitFor(() => expect(norm(must(".file-need", projectHeader("peak-coach")))).toBe("trust?"));
  expect(norm(must(".file-need", projectHeader("billing")))).toBe("approve?");
  expect($(".file-need", projectHeader("vendetta"))).toBeNull();
  expect(norm(must(".file-need", projectHeader("shop")))).toBe("trust?");
  expect(must(".file-need", projectHeader("recipes"))).toHaveClass("is-alarm");
  expect(must(".file-need", projectHeader("shop"))).toHaveAttribute("title", expect.stringMatching(/waits for you to trust the project/));
  expect(norm(must(".file-need", projectHeader("api")))).toBe("approve?");
  await waitFor(() => expect(texts(".sidebar .project .project__name")).toEqual(["Chats", "vendetta", "peak-coach", "groceries", "acme-art.shop", "garden", "billing", "docs-site", "recipes", "shop", "api"]));
});

test("a project's vendetta.toml is one line: how many agents, whether it is trusted, and what waits for the owner", async () => {
  await open("#/project/shop");
  const line = (folder: string) => norm(within(fileCard(folder)).getByRole("button"));
  await waitFor(() => expect(line("~/shop")).toMatch(/^vendetta\.toml ?\d+ agents? ?Trust…$/));
  const { user } = await open("#/project/api");
  await waitFor(() => expect(line("~/api")).toMatch(/· trusted ?2 to approve$/));
  for (const [id, title] of [["Agent Docs", "Approve docs?"], ["weekly-deps", "Approve weekly-deps?"]]) {
    await user.click(within(rowWith(pendingItems(await openFile(user, "~/api")), id!, "li")).getByRole("button", { name: "Approve" }));
    await user.click(within(await screen.findByRole("dialog", { name: title })).getByRole("button", { name: "Approve" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  }
  await waitFor(() => expect(line("~/api")).toMatch(/· trusted$/));
});

test("opens a project file's details from its line: state, agents, schedules in words, what awaits approval, and its actions", async () => {
  let { user } = await open("#/project/billing");
  await openFile(user, "~/billing");
  const info = () => screen.getByRole("dialog", { name: "vendetta.toml in ~/billing" });
  await waitFor(() => expect(must(".file-info__facts", info())).toHaveTextContent("/home/demo/billing"));
  expect(must(".file-info__facts", info())).toHaveTextContent("Trusted · 2 awaiting approval");
  const agents = () => within(info()).getByRole("region", { name: "Agents" });
  await waitFor(() => expect(all("li", agents())).toHaveLength(4));
  expect(must('li[data-declared="lead"]', agents())).toHaveTextContent("claude · opus · high · manages a team");
  expect(must('li[data-declared="tests"]', agents())).toHaveTextContent("Failed: kept exiting: it exited soon after starting, five times in a row");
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

test("a declared agent says its id where its name differs, and the project's search finds it by either", async () => {
  const { user, store } = await open("#/project/billing");
  const info = await openFile(user, "~/billing");
  expect(norm(must('[data-declared="lead"] .item__line', info))).toBe("Billing leadleadRunning");
  await user.keyboard("{Escape}");
  const main = within(screen.getByRole("main", { name: "billing" }));
  const found = () => all(".row", main.getByRole("region", { name: "Agents" })).map((r) => r.dataset.declared ?? norm($(".row__title", r)));
  const search = main.getByRole("searchbox", { name: "Search billing" });
  // Each under its manager, whether a chat shows it or not.
  await user.type(search, "backend");
  await waitFor(() => expect(found()).toEqual(["Billing lead", "Invoice API"]));
  await user.clear(search);
  await user.type(search, "docs");
  await waitFor(() => expect(found()).toEqual(["Billing lead", "docs"]));
  // A manager that matches keeps its team, the one no chat shows too.
  await user.clear(search);
  await user.type(search, "billing lead");
  await waitFor(() => expect(found()).toEqual(["Billing lead", "Ledger tests", "Invoice API", "docs"]));
  await store.setManagers("t17", ["t16", "t18"]);
  await user.clear(search);
  await waitFor(() => expect(found().filter((name) => name === "Invoice API")).toHaveLength(2));
  await user.type(search, "backend");
  await waitFor(() => expect(found()).toEqual(["Billing lead", "Ledger tests", "Invoice API", "Invoice API"]));
  // Listed under each of its managers, it counts once.
  expect(norm($(".num", main.getByRole("region", { name: "Agents" })))).toBe("3");
});

test("a declared agent out of reach or in a stopped sandbox reads as unknown", async () => {
  const { store } = await openApp("#/project/billing", {
    before: async () => {
      await mock("/fleet?on");
      await mock("/on-workers?vm=t16");
      await mock("/state?topic=t16&state=running");
    },
  });
  await waitFor(() => expect(store.projectFiles?.some((f) => f.folder === "/home/demo/billing")).toBe(true));
  const file = store.projectFiles!.find((f) => f.folder === "/home/demo/billing")!;
  // This page's own, as its store is.
  const { DeclaredRow } = await import("./ProjectFiles");
  const shown = render(<DeclaredRow file={file} agent={file.agents.find((a) => a.id === "lead")!} depth={0} onConfirm={() => {}} />);
  const mark = () => must(".row__glyph [role=img]", shown.container).getAttribute("aria-label");
  await waitFor(() => expect(mark()).toBe("Working"));
  expect(norm(must(".row__top", shown.container))).toBe("Billing leadlead");
  await mock("/fleet?vm=unreachable");
  await waitFor(() => expect(mark()).toBe("Unknown"));
});

test("a declared manager no chat shows folds its team, and stays folded as another team folds", async () => {
  const { user, store } = await open("#/project/billing");
  await waitFor(() => expect(store.projectFiles?.some((f) => f.folder === "/home/demo/billing")).toBe(true));
  // One more in its file, in the team of the one no chat shows.
  store.projectFiles = store.projectFiles!.map((f) => (f.folder === "/home/demo/billing" ? { ...f, agents: [...f.agents, { id: "faq", state: "paused" as const, provider: "claude", manager: "docs" }] } : f));
  store.changed();
  const main = within(screen.getByRole("main", { name: "billing" }));
  const agents = () => main.getByRole("region", { name: "Agents" });
  const found = () => all(".row", agents()).map((r) => r.dataset.declared ?? norm($(".row__title", r)));
  await waitFor(() => expect(found()).toEqual(["Billing lead", "Ledger tests", "Invoice API", "docs", "faq", "Invoice export"]));
  const fold = (name: string) => all<HTMLButtonElement>(".team-fold", agents()).find((b) => b.getAttribute("aria-label") === name)!;
  await user.click(fold("Hide 1 agent"));
  await waitFor(() => expect(found()).not.toContain("faq"));
  expect(norm($(".num", agents()))).toBe("6");
  await user.type(main.getByRole("searchbox", { name: "Search billing" }), "faq");
  await waitFor(() => expect(found()).toEqual(["Billing lead", "docs", "faq"]));
  expect(fold("Hide 1 agent")).toBeDisabled();
  store.toggleTeam("t16");
  expect(store.foldedTeams).toEqual(["declared:/home/demo/billing#docs", "t16"]);
});

test("a project's search opens the folded team that holds the match, with nothing to fold there", async () => {
  const { user } = await open("#/project/billing", { "mock.foldedTeams": JSON.stringify(["t16"]) });
  const main = within(screen.getByRole("main", { name: "billing" }));
  const agents = () => main.getByRole("region", { name: "Agents" });
  const found = () => all(".row", agents()).map((r) => r.dataset.declared ?? norm($(".row__title", r)));
  const counted = () => norm($("h2 .num, h3 .num, .num", agents()));
  // Folded, it hides those no chat shows too, and says how many; the count stays.
  await waitFor(() => expect(counted()).toBe("5"));
  await waitFor(() => expect(found()).toEqual(["Billing lead", "Invoice export"]));
  await waitFor(() => expect(all(".team-fold", agents()).map((b) => b.getAttribute("aria-label"))).toEqual(["Show 3 agents"]));
  expect(all(".team-fold", agents()).filter((b) => !(b as HTMLButtonElement).disabled)).not.toHaveLength(0);
  const search = main.getByRole("searchbox", { name: "Search billing" });
  await user.type(search, "ledger");
  await waitFor(() => expect(found()).toEqual(["Billing lead", "Ledger tests"]));
  expect(all(".team-fold", agents()).filter((b) => !(b as HTMLButtonElement).disabled)).toHaveLength(0);
  await user.clear(search);
  await waitFor(() => expect(found()).not.toContain("Ledger tests"));
});
