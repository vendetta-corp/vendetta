// The overview's dashboard against the mock: lanes and their counts, questions and approvals
// answered on their cards, filters and search, the keyboard, the bottom strip, ended
// conversations, and a phone's pages. How cards travel between lanes, the todo bar's width,
// what a phone's pager scrolls into view, and frame times with many cards need a browser:
// e2e/dashboard.spec.ts.
import { describe, expect, test } from "vitest";
import { all, mock, openApp, poll, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

const dashEl = () => screen.getByRole("main", { name: "Overview" });
const dash = () => within(dashEl());
const laneEl = (name: string) => dash().getByRole("region", { name });
const lane = (name: string) => within(laneEl(name));
const card = (title: string) => dash().queryByRole("group", { name: title });
const cardEl = (title: string) => dash().getByRole("group", { name: title });
const count = (name: string) => laneEl(name).querySelector(".dash-lane__head .dash-count__in");
const texts = (selector: string, root: ParentNode) => all(selector, root).map((el) => el.textContent?.trim());
const active = () => dash().queryByRole("group", { name: "Active filters" });

const DESKTOP = { width: 1280, height: 800 };
const PHONE = { width: 390, height: 844 };

async function openDash() {
  const app = await openApp("#/", DESKTOP);
  await waitFor(() => expect(dash().getByRole("heading", { name: "Overview" })).toBeInTheDocument());
  return app;
}

describe("desktop", () => {
  test("shows every agent in its lane with counts, its project, provider, todo, team, and schedule", async () => {
    await openDash();
    await waitFor(() => expect(dashEl().querySelector(".dash-verdict")?.textContent).toMatch(/^2 agents need you · \d+ working$/));
    await waitFor(() => expect(lane("Needs you").getAllByRole("group")).toHaveLength(2));
    expect(count("Needs you")).toHaveTextContent(/^2$/);
    expect(card("Fix the HUD resize")).toBeInTheDocument();
    expect(lane("Needs you").getByRole("group", { name: "Release notes" })).toBeInTheDocument();
    expect(lane("Working").getByRole("group", { name: "Web client parity" })).toBeInTheDocument();
    expect(lane("Ready").getByRole("group", { name: "Checkout copy" })).toBeInTheDocument();
    expect(lane("Ended today").getByRole("group", { name: "Personal coach" })).toBeInTheDocument();
    expect(count("Working")).toHaveTextContent(new RegExp(`^${lane("Working").getAllByRole("group").length}$`));

    // A question says so in its tone; an approval shows its call in mono.
    expect(cardEl("Fix the HUD resize").querySelector(".dash-card__kicker")).toHaveTextContent(/^Question$/);
    expect(cardEl("Release notes").querySelector(".dash-card__kicker")).toHaveTextContent(/^Approval$/);
    expect(cardEl("Release notes").querySelector("code")).toHaveTextContent(/^Run git push origin main$/);
    // A tool call in flight in mono; a ready agent's last reply.
    await waitFor(() => expect(cardEl("Web client parity").querySelector(".dash-card__line.is-mono")).toHaveTextContent(/^Bash\(bun run e2e --grep 'working line'\)$/));
    expect(cardEl("Checkout copy").querySelector(".dash-card__line")?.textContent).not.toBe("");

    // The meta line: project, provider, todo progress, team, and the schedule that started it.
    const parity = cardEl("Web client parity");
    expect(parity.querySelector(".dash-meta")).toHaveTextContent(/^vendetta$/);
    expect(within(parity).getByRole("img", { name: "Claude" })).toBeInTheDocument();
    expect(parity.querySelector(".dash-todo")).toHaveTextContent(/^2\/5$/);
    expect(parity.querySelector(".dash-team")).toHaveTextContent(/^↳ Fix the HUD resize$/);
    expect(cardEl("Fix the HUD resize").querySelector(".dash-team")).toHaveTextContent(/^Manages 2$/);
    expect(cardEl("Resumed audit").querySelector(".dash-schedule")).toHaveTextContent(/^⏱ daily-health-check$/);
    // The project's colour square is coloured.
    expect(parity.querySelectorAll(".dash-square.has-pc")).toHaveLength(1);

    // The todo moves on.
    await mock("/todo?topic=t1&done=4&total=5");
    await waitFor(() => expect(cardEl("Web client parity").querySelector(".dash-todo")).toHaveTextContent(/^4\/5$/));
  });

  test("answers a question on its card through its button, and the card leaves Needs you", async () => {
    const presses = sentFrames(["press"]);
    const { user } = await openDash();
    // The recommended option first and filled.
    const answers = () => all(".dash-answer", cardEl("Fix the HUD resize"));
    await waitFor(() => expect(answers().map((el) => el.textContent?.trim())).toEqual(["Top right", "Bottom right", "Follow the focused pane"]));
    expect(answers()[0]).toHaveClass("btn--primary");
    await user.click(answers().find((el) => el.textContent?.includes("Bottom right"))!);
    await poll(() => presses.length, (n) => expect(n).toBe(1));
    expect(presses[0]).toMatchObject({ type: "press", topic: "t2" });
    await waitFor(() => expect(lane("Needs you").queryByRole("group", { name: "Fix the HUD resize" })).toBeNull());
    await waitFor(() => expect(count("Needs you")).toHaveTextContent(/^1$/));
    // The agent goes on working, then is ready.
    await waitFor(() => expect(lane("Working").queryByRole("group", { name: "Fix the HUD resize" }) ?? lane("Ready").queryByRole("group", { name: "Fix the HUD resize" })).not.toBeNull());
  });

  test("approves and denies on the card, by button and by key", async () => {
    const presses = sentFrames(["press"]);
    let { user } = await openDash();
    await waitFor(() => expect(texts(".dash-answer", cardEl("Release notes"))).toEqual(["Approve", "Deny"]));
    await user.click(all(".dash-answer", cardEl("Release notes")).find((el) => el.textContent?.includes("Approve"))!);
    await poll(() => presses.map((p) => p.data), (data) => expect(data).toEqual(["a:t3dialog:allow"]));
    await waitFor(() => expect(lane("Needs you").queryByRole("group", { name: "Release notes" })).toBeNull());

    // Deny, from the keyboard on the focused card.
    ({ user } = await openDash());
    const notes = await waitFor(() => cardEl("Release notes"));
    notes.focus();
    await waitFor(() => expect(cardEl("Release notes")).toHaveClass("is-focused"));
    await user.keyboard("d");
    await poll(() => presses.map((p) => p.data), (data) => expect(data).toEqual(["a:t3dialog:deny"]));
    await waitFor(() => expect(lane("Needs you").queryByRole("group", { name: "Release notes" })).toBeNull());
  });

  test("filters by project and provider, and searches", async () => {
    const { user } = await openDash();
    const filters = () => within(dash().getByRole("toolbar", { name: "Filters" }));
    await waitFor(() => expect(filters().getByRole("button", { name: "All projects" })).toHaveAttribute("aria-pressed", "true"));
    await user.click(await waitFor(() => filters().getByRole("button", { name: "acme-art.shop" })));
    await waitFor(() => expect(filters().getByRole("button", { name: "All projects" })).toHaveAttribute("aria-pressed", "false"));
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
    await waitFor(() => expect(card("Web client parity")).toBeNull());
    expect(count("Needs you")).toHaveTextContent(/^0$/);
    expect(laneEl("Needs you")).toHaveTextContent("Nothing waiting");
    await user.click(filters().getByRole("button", { name: "All projects" }));
    await waitFor(() => expect(card("Web client parity")).not.toBeNull());

    await user.click(filters().getByRole("button", { name: "Any provider" }));
    await user.click(await screen.findByRole("menuitemradio", { name: /OpenCode/ }));
    await waitFor(() => expect(card("Product photos")).not.toBeNull());
    await waitFor(() => expect(card("Checkout copy")).toBeNull());
    await user.click(filters().getByRole("button", { name: "OpenCode" }));
    await user.click(await screen.findByRole("menuitemradio", { name: /Any provider/ }));
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());

    // `/` searches; Esc clears it.
    await user.keyboard("/");
    const search = () => dash().getByRole("searchbox", { name: "Search agents" });
    await waitFor(() => expect(search()).toHaveFocus());
    await user.keyboard("photos");
    await waitFor(() => expect(card("Checkout copy")).toBeNull());
    expect(card("Product photos")).not.toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(search()).toHaveValue(""));
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
  });

  test("steps through lanes and cards with the keyboard, opens, and answers", async () => {
    const presses = sentFrames(["press"]);
    const { user } = await openDash();
    await waitFor(() => expect(card("Fix the HUD resize")).not.toBeNull());
    await user.keyboard("{ArrowDown}");
    const first = () => lane("Needs you").getAllByRole("group")[0];
    await waitFor(() => expect(first()).toHaveClass("is-focused"));
    expect(first()).toHaveFocus();
    await user.keyboard("{ArrowRight}");
    await waitFor(() => expect(lane("Working").getAllByRole("group")[0]).toHaveClass("is-focused"));
    await user.keyboard("{ArrowDown}");
    await waitFor(() => expect(lane("Working").getAllByRole("group")[1]).toHaveClass("is-focused"));
    await user.keyboard("{ArrowLeft}");
    await waitFor(() => expect(lane("Needs you").getAllByRole("group")[1]).toHaveClass("is-focused"));
    // The question's first option by its number.
    cardEl("Fix the HUD resize").focus();
    await user.keyboard("1");
    await poll(() => presses.length, (n) => expect(n).toBe(1));
    // Enter opens the focused card's chat.
    cardEl("Checkout copy").focus();
    await user.keyboard("{Enter}");
    await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t4$/));
  });

  test("the bottom strip shows the next runs and today's tasks, and opens them", async () => {
    const { user } = await openDash();
    const strip = () => within(dash().getByRole("region", { name: "Coming up" }));
    await waitFor(() => expect(strip().getByRole("button", { name: "Next runs" })).toHaveTextContent("daily-health-check"));
    await waitFor(() => expect(strip().getByRole("button", { name: "Today's tasks" })).toHaveTextContent("overdue"));
    await user.click(strip().getByRole("button", { name: "Next runs" }));
    await waitFor(() => expect(location.hash).toMatch(/#\/schedules$/));
    history.back();
    await user.click(await waitFor(() => strip().getByRole("button", { name: "Today's tasks" })));
    await waitFor(() => expect(location.hash).toMatch(/#\/tasks$/));
  });

  test("an ended conversation's menu resumes it; a live card's hover offers open, terminal, and stop", async () => {
    const agents = sentFrames(["agents"]);
    const { user } = await openDash();
    await user.click(await waitFor(() => within(cardEl("Personal coach")).getByRole("button", { name: "Actions for Personal coach" })));
    await user.click(await screen.findByRole("menuitem", { name: "Resume" }));
    await user.click(await waitFor(() => within(screen.getByRole("dialog")).getByRole("button", { name: /^Resume/ })));
    await poll(() => agents.some((f) => f.action === "resume"), (resumed) => expect(resumed).toBe(true));
    await waitFor(() => expect(cardEl("Personal coach").querySelector(".state-dot.is-starting")).not.toBeNull());

    const parity = () => within(cardEl("Web client parity"));
    await user.hover(cardEl("Web client parity"));
    expect(parity().getByRole("button", { name: "Terminal of Web client parity" })).toBeInTheDocument();
    await user.click(parity().getByRole("button", { name: "Stop Web client parity" }));
    await screen.findByRole("dialog", { name: "Stop Web client parity?" });
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Stop Web client parity?" })).toBeNull());
    await user.click(parity().getByRole("button", { name: "Open Web client parity" }));
    await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t1$/));
  });

  test("schedule problems and project files waiting show as notices", async () => {
    await openDash();
    const notices = () => dash().getByRole("list", { name: "Notices" });
    await waitFor(() => expect(notices()).toHaveTextContent("Needs recovery"));
    await waitFor(() => expect(notices()).toHaveTextContent("vendetta.toml waits for you to trust its folder"));
  });

  test("a worker an install left on its old build asks for a restart, first among the notices", async () => {
    await openDash();
    const notices = () => dash().getByRole("list", { name: "Notices" });
    await waitFor(() => expect(notices()).toHaveTextContent("Needs recovery"));
    // It comes after the page was drawn, as the dashboard publishes it again.
    await mock("/ui?replaced=1");
    await waitFor(() => expect(within(notices()).getAllByRole("listitem")[0]).toHaveTextContent("Restart the worker"));
    expect(notices()).toHaveTextContent("It still runs the old build");
    await mock("/ui?replaced=0");
    await waitFor(() => expect(notices()).not.toHaveTextContent("Restart the worker"));
  });

  test("filters by team, a sub-team's members too, with a project; chips remove each; kept across a reload", async () => {
    const { user } = await openDash();
    const filters = () => within(dash().getByRole("toolbar", { name: "Filters" }));
    expect(active()).toBeNull();
    await user.click(await waitFor(() => filters().getByRole("button", { name: "Any team" })));
    await user.click(await screen.findByRole("menuitemradio", { name: "Docs lead" }));
    // Docs lead, its members, and its sub-manager's members, in any project.
    await waitFor(() => expect(card("Checkout copy")).toBeNull());
    for (const title of ["Docs lead", "Changelog sweep", "API reference lead", "Endpoint examples", "Error codes table"]) expect(card(title)).not.toBeNull();
    expect(card("Web client parity")).toBeNull();
    // With a project: only the team's agents in it.
    await user.click(filters().getByRole("button", { name: "docs-site" }));
    await waitFor(() => expect(card("Changelog sweep")).toBeNull());
    expect(card("Endpoint examples")).not.toBeNull();
    expect(within(active()!).getByText("Team: Docs lead")).toBeInTheDocument();
    expect(within(active()!).getByText("Project: docs-site")).toBeInTheDocument();
    // Kept on this device.
    await reloadApp();
    await waitFor(() => expect(within(active()!).getByText("Team: Docs lead")).toBeInTheDocument());
    await waitFor(() => expect(card("Endpoint examples")).not.toBeNull());
    expect(card("Changelog sweep")).toBeNull();
    // Each chip removes its filter; Clear removes them all.
    await user.click(within(active()!).getByRole("button", { name: "Remove Project: docs-site" }));
    await waitFor(() => expect(card("Changelog sweep")).not.toBeNull());
    expect(card("Checkout copy")).toBeNull();
    await user.keyboard("/");
    await waitFor(() => expect(dash().getByRole("searchbox", { name: "Search agents" })).toHaveFocus());
    await user.keyboard("examples");
    await waitFor(() => expect(within(active()!).getByText("Search: examples")).toBeInTheDocument());
    await waitFor(() => expect(card("Docs lead")).toBeNull());
    await user.click(within(active()!).getByRole("button", { name: "Clear" }));
    await waitFor(() => expect(active()).toBeNull());
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
    expect(dash().getByRole("searchbox", { name: "Search agents" })).toHaveValue("");
  });

  test("a manager's card shows its team", async () => {
    const { user } = await openDash();
    const lead = await waitFor(() => cardEl("API reference lead"));
    await user.hover(lead);
    await user.click(within(lead).getByRole("button", { name: "Show the team of API reference lead" }));
    await waitFor(() => expect(card("Docs lead")).toBeNull());
    for (const title of ["API reference lead", "Endpoint examples", "Error codes table"]) expect(card(title)).not.toBeNull();
    expect(within(active()!).getByText("Team: API reference lead")).toBeInTheDocument();
    // Its menu offers it too; a member's does not.
    await user.pointer({ keys: "[MouseRight]", target: cardEl("Endpoint examples") });
    await screen.findAllByRole("menuitem");
    expect(screen.queryByRole("menuitem", { name: "Show team" })).toBeNull();
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryAllByRole("menuitem")).toHaveLength(0));
    await user.pointer({ keys: "[MouseRight]", target: cardEl("API reference lead") });
    await screen.findByRole("menuitem", { name: "Show team" });
  });
});

describe("phone", () => {
  /** A phone's overview, opened from the chat list. */
  async function openOverview() {
    const app = await openApp("#/", PHONE);
    await app.user.click(screen.getAllByRole("button", { name: "Overview" })[0]);
    await waitFor(() => expect(location.hash).toMatch(/#\/p\/dashboard\/overview$/));
    await waitFor(() => expect(dashEl()).toBeInTheDocument());
    return app;
  }
  const tabs = () => within(dash().getByRole("tablist", { name: "Lanes" }));

  test("lanes are pages under tabs with counts, opening on Needs you, with what comes up at its end", async () => {
    const { user } = await openOverview();
    await waitFor(() => {
      const shown = tabs().getAllByRole("tab").map((el) => el.textContent ?? "");
      expect(shown).toHaveLength(4);
      expect(shown[0]).toMatch(/^Needs you\s*2$/);
      expect(shown[1]).toMatch(/^Working\s*\d+$/);
      expect(shown[2]).toMatch(/^Ready\s*\d+$/);
      expect(shown[3]).toBe("Ended");
    });
    expect(tabs().getByRole("tab", { name: /Needs you/ })).toHaveAttribute("aria-selected", "true");
    expect(card("Fix the HUD resize")).not.toBeNull();
    await waitFor(() => expect(dash().getByRole("region", { name: "Coming up" })).toHaveTextContent("daily-health-check"));

    // Its pages hold every lane's cards; which a tab scrolls to is layout.
    expect(card("Web client parity")).not.toBeNull();

    // The filter sheet narrows to a project.
    await user.click(dash().getByRole("button", { name: "Filter" }));
    await user.click(await waitFor(() => within(screen.getByRole("dialog", { name: "Filter" })).getByRole("button", { name: "acme-art.shop" })));
    await user.keyboard("{Escape}");
    await waitFor(() => expect(card("Web client parity")).toBeNull());
    expect(card("Checkout copy")).not.toBeNull();
  });

  test("answers a question on its card and opens a card's chat", async () => {
    const { user } = await openOverview();
    await user.click(await waitFor(() => all(".dash-answer", cardEl("Fix the HUD resize")).find((el) => el.textContent?.includes("Top right"))!));
    await waitFor(() => expect(within(dash().getByRole("tabpanel", { name: "Needs you" })).queryByRole("group", { name: "Fix the HUD resize" })).toBeNull());
    await user.click(cardEl("Release notes").querySelector<HTMLElement>(".dash-card__title")!);
    await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t3$/));
  });

  test("the filter sheet picks a team, its chips remove filters, and a manager's menu shows its team", async () => {
    const { user } = await openOverview();
    await user.click(await waitFor(() => dash().getByRole("button", { name: "Filter" })));
    const sheet = () => within(screen.getByRole("dialog", { name: "Filter" }));
    await user.click(await waitFor(() => sheet().getByRole("button", { name: "Any team" })));
    await user.click(await screen.findByRole("menuitemradio", { name: "Docs lead" }));
    await user.click(await waitFor(() => sheet().getByRole("button", { name: "docs-site" })));
    await waitFor(() => expect(within(sheet().getByRole("group", { name: "Active filters" })).getByText("Team: Docs lead")).toBeInTheDocument());
    await user.keyboard("{Escape}");
    await waitFor(() => expect(dash().getByRole("button", { name: "Filter" })).toHaveAttribute("aria-pressed", "true"));
    await user.click(tabs().getByRole("tab", { name: /Ready/ }));
    await waitFor(() => expect(card("Endpoint examples")).not.toBeNull());
    expect(card("Changelog sweep")).toBeNull();
    // Kept across a reload.
    await reloadApp();
    await waitFor(() => expect(dash().getByRole("button", { name: "Filter" })).toHaveAttribute("aria-pressed", "true"));
    await user.click(dash().getByRole("button", { name: "Filter" }));
    await user.click(await waitFor(() => within(sheet().getByRole("group", { name: "Active filters" })).getByRole("button", { name: "Clear" })));
    await waitFor(() => expect(sheet().queryByRole("group", { name: "Active filters" })).toBeNull());
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Filter" })).toBeNull());
    await user.click(tabs().getByRole("tab", { name: /Ready/ }));
    await user.pointer({ keys: "[MouseRight]", target: await waitFor(() => cardEl("API reference lead")) });
    await user.click(await screen.findByRole("menuitem", { name: "Show team" }));
    await waitFor(() => expect(card("Docs lead")).toBeNull());
    expect(card("Endpoint examples")).not.toBeNull();
  });
});
