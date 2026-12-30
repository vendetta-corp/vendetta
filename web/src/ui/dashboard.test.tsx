// The overview's dashboard against the mock: lanes and their counts, questions and approvals
// answered on their cards, filters and search, the keyboard, the bottom strip, ended
// conversations, and a phone's pages. How cards travel between lanes, the todo bar's width,
// what a phone's pager scrolls into view, and frame times with many cards need a browser:
// e2e/dashboard.spec.ts.
import { act } from "@testing-library/react";
import { describe, expect, test } from "vitest";
import { agentsSent, all, go, mock, openApp, poll, reloadApp, screen, sentFrames, waitFor, within, doAction } from "../test/app";

const dashEl = () => screen.getByRole("main", { name: "Overview" });
const dash = () => within(dashEl());
const laneEl = (name: string) => dash().getByRole("region", { name });
const lane = (name: string) => within(laneEl(name));
const card = (title: string) => dash().queryByRole("group", { name: title });
const cardEl = (title: string) => dash().getByRole("group", { name: title });
const count = (name: string) => laneEl(name).querySelector(".dash-lane__head .dash-count__in");
const texts = (selector: string, root: ParentNode) => all(selector, root).map((el) => el.textContent?.trim());
const active = () => dash().queryByRole("group", { name: "Active filters" });
const mutedToggle = () => within(dash().getByRole("radiogroup", { name: "Hide muted or Show muted" }));
const laneCardNames = (name: string) => all(".dash-card__title", laneEl(name)).map((el) => el.textContent?.trim());

const DESKTOP = { width: 1280, height: 800 };
const PHONE = { width: 390, height: 844 };

async function openDash() {
  const app = await openApp("#/p/dashboard/overview", DESKTOP);
  await waitFor(() => expect(dash().getByRole("heading", { name: "Overview" })).toBeInTheDocument());
  return app;
}

describe("desktop", () => {
  test("shows every agent in its lane with counts, its project, provider, todo, team, and schedule", async () => {
    await openDash();
    await waitFor(() => expect(dashEl().querySelector(".screen__sub")?.textContent).toMatch(/^3 need you · \d+ working$/));
    // What asks first, then what is out of usage.
    await waitFor(() => expect(laneCardNames("Needs you")).toEqual(["Fix the HUD resize", "Release notes", "Invoice export"]));
    expect(count("Needs you")).toHaveTextContent(/^3$/);
    expect(lane("Working").getByRole("group", { name: "Web client parity" })).toBeInTheDocument();
    expect(lane("Ready").getByRole("group", { name: "Checkout copy" })).toBeInTheDocument();
    expect(lane("Ended today").getByRole("group", { name: "Personal coach" })).toBeInTheDocument();
    expect(count("Working")).toHaveTextContent(new RegExp(`^${lane("Working").getAllByRole("group").length}$`));

    // The state's mark, then what it asks, wants to run, or waits for.
    const line = (title: string) => cardEl(title).querySelector(".dash-card__line");
    expect(within(cardEl("Fix the HUD resize")).getByRole("img", { name: "Question waiting" })).toBeInTheDocument();
    expect(line("Fix the HUD resize")).toHaveTextContent(/^Where should the HUD anchor\?$/);
    expect(within(cardEl("Release notes")).getByRole("img", { name: "Approval required" })).toBeInTheDocument();
    expect(line("Release notes")).toHaveTextContent(/^Wants to run git push origin main$/);
    expect(line("Invoice export")).toHaveTextContent(/^Usage limit · resets in /);
    // What a working one does; a ready one's last reply.
    await waitFor(() => expect(line("Web client parity")).toHaveTextContent(/^Running bun run e2e --grep 'working line'$/));
    expect(line("Checkout copy")?.textContent).not.toBe("");

    // Its harness and where it runs, then its plan's progress and its team.
    const parity = cardEl("Web client parity");
    expect(within(parity.querySelector<HTMLElement>(".place")!).getByRole("img", { name: "Claude" })).toBeInTheDocument();
    expect(parity.querySelector(".place")).toHaveTextContent(/^vendetta$/);
    expect(parity.querySelector(".dash-todo")).toHaveTextContent(/^2\/5$/);
    expect(parity.querySelector(".dash-team")).toHaveTextContent(/^under Fix the HUD resize$/);
    // A manager's members fold under it, or are counted on its card where their cards are elsewhere.
    expect(lane("Needs you").getByRole("button", { name: /^Team of Fix the HUD resize: 2 members/ })).toBeInTheDocument();
    expect(cardEl("Docs lead").querySelector(".dash-members")).toHaveTextContent(/^2 of 4 working$/);
    // Muted agents (such as Resumed audit) are hidden by default until Show muted is selected.
    expect(card("Resumed audit")).toBeNull();

    // The todo moves on.
    await mock("/todo?topic=t1&done=4&total=5");
    await waitFor(() => expect(cardEl("Web client parity").querySelector(".dash-todo")).toHaveTextContent(/^4\/5$/));
  });

  test("hides muted agents by default and reveals them when Show muted is toggled", async () => {
    const { user } = await openDash();
    await waitFor(() => expect(mutedToggle().getByRole("radio", { name: "Hide muted" })).toHaveAttribute("aria-checked", "true"));
    expect(card("Resumed audit")).toBeNull();
    expect(card("Changelog sweep")).toBeNull();
    await user.click(mutedToggle().getByRole("radio", { name: "Show muted" }));
    await waitFor(() => expect(mutedToggle().getByRole("radio", { name: "Show muted" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => expect(card("Resumed audit")).not.toBeNull());
    expect(cardEl("Resumed audit").querySelector(".dash-schedule")).toHaveTextContent(/^daily-health-check$/);
    // Toggled state is remembered per device.
    await reloadApp();
    await waitFor(() => expect(mutedToggle().getByRole("radio", { name: "Show muted" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => expect(card("Resumed audit")).not.toBeNull());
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
    await waitFor(() => expect(count("Needs you")).toHaveTextContent(/^2$/));
    // The agent goes on working, then is ready.
    await waitFor(() => expect(lane("Working").queryByRole("group", { name: "Fix the HUD resize" }) ?? lane("Ready").queryByRole("group", { name: "Fix the HUD resize" })).not.toBeNull());
  });

  test("each lane's title has its state's mark, and a long command opens to all of it", async () => {
    // Only its height tells a line that is cut: no layout here.
    const tall = Object.getOwnPropertyDescriptor(Element.prototype, "scrollHeight");
    Object.defineProperty(Element.prototype, "scrollHeight", { configurable: true, get() { return (this as Element).classList.contains("is-ask") && this.textContent.includes("Wants to run") ? 200 : 0; } });
    try {
      const { user } = await openDash();
      await waitFor(() => expect(cardEl("Release notes")).toBeInTheDocument());
      expect(laneEl("Needs you").querySelector(".dash-lane__head .state-dot")).toHaveClass("tone-ask");
      expect(laneEl("Working").querySelector(".dash-lane__head .state-dot")).toHaveClass("tone-live");
      const all = await within(cardEl("Release notes")).findByRole("button", { name: "Show all" });
      expect(within(cardEl("Fix the HUD resize")).queryByRole("button", { name: "Show all" })).toBeNull();
      act(() => all.focus());
      await user.keyboard("{Enter}");
      expect(cardEl("Release notes").querySelector(".dash-card__line")).toHaveClass("is-open");
      expect(location.hash).toBe("#/p/dashboard/overview");
      await user.click(within(cardEl("Release notes")).getByRole("button", { name: "Show less" }));
      expect(cardEl("Release notes").querySelector(".dash-card__line")).not.toHaveClass("is-open");
      // Another that comes to wait changes its words, not the request being read.
      await user.click(within(cardEl("Release notes")).getByRole("button", { name: "Show all" }));
      await mock("/command-approval?topic=t3");
      await waitFor(() => expect(cardEl("Release notes").querySelector(".dash-card__line")).toHaveTextContent(/^2 approvals · /));
      expect(cardEl("Release notes").querySelector(".dash-card__line")).toHaveClass("is-open");
    } finally {
      if (tall) Object.defineProperty(Element.prototype, "scrollHeight", tall);
    }
  });

  test("approves and denies on the card, by button and by key", async () => {
    const presses = sentFrames(["press"]);
    let { user } = await openDash();
    await waitFor(() => expect(texts(".dash-answer", cardEl("Release notes"))).toEqual(["Allow once", "Deny"]));
    await user.click(all(".dash-answer", cardEl("Release notes")).find((el) => el.textContent?.includes("Allow"))!);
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

  test("a card's words and its answers are one request's, whatever came after it", async () => {
    const presses = sentFrames(["press"]);
    const { user } = await openDash();
    const line = () => cardEl("Release notes").querySelector(".dash-card__line");
    await waitFor(() => expect(line()).toHaveTextContent(/^Wants to run git push origin main$/));
    // A reply after it takes no words from over its buttons.
    await mock(`/say?topic=t3&text=${encodeURIComponent("The changelog is tidy too.")}`);
    await waitFor(() => expect(cardEl("Release notes").querySelector(".dash-card__end")).toHaveTextContent("now"));
    expect(line()).toHaveTextContent(/^Wants to run git push origin main$/);
    // A second request takes nothing from under a finger; it takes the card, buttons and all, once the first is answered.
    await mock("/command-approval?topic=t3");
    await waitFor(() => expect(line()).toHaveTextContent(/^2 approvals · Wants to run git push origin main$/));
    await user.click(all(".dash-answer", cardEl("Release notes"))[0]);
    await waitFor(() => expect(line()).toHaveTextContent(/^Wants to run \.\/deploy\.sh --env staging$/));
    await user.click(all(".dash-answer", cardEl("Release notes"))[0]);
    await poll(() => presses.map((p) => p.data), (data) => expect(data).toEqual(["a:t3dialog:allow", expect.stringMatching(/^a:t3dialog\d+:allow$/)]));
  });

  test("a card answered comes back at once for an approval only the terminal answers", async () => {
    const { user } = await openDash();
    await waitFor(() => expect(texts(".dash-answer", cardEl("Release notes"))).toEqual(["Allow once", "Deny"]));
    await mock("/command-approval?topic=t3&call=terminal");
    const line = () => screen.queryByRole("group", { name: "Release notes" })?.querySelector(".dash-card__line");
    await waitFor(() => expect(line()).toHaveTextContent(/^2 approvals · Wants to run git push/));
    await user.click(all(".dash-answer", cardEl("Release notes"))[0]);
    await waitFor(() => expect(line()).toHaveTextContent(/^Subagent “Release notes review” wants to run mkdir -p exp$/), { timeout: 4000 });
    expect(texts(".dash-answer", cardEl("Release notes"))).not.toContain("Allow once");
  });

  test("an agent out of reach says so on its card, and takes no answer there", async () => {
    await openApp("#/p/dashboard/overview", {
      ...DESKTOP,
      before: async () => {
        await mock("/fleet?on");
        await mock("/on-workers?vm=t3");
      },
    });
    await waitFor(() => expect(texts(".dash-answer", cardEl("Release notes"))).toEqual(["Allow once", "Deny"]));
    const reply = () => within(cardEl("Release notes")).queryByRole("button", { name: "Reply to Release notes" });
    expect(reply()).toBeInTheDocument();
    await mock("/fleet?vm=unreachable");
    await waitFor(() => expect(within(cardEl("Release notes")).getByRole("img", { name: "Unknown" })).toBeInTheDocument());
    expect(texts(".dash-card__answers .btn", cardEl("Release notes"))).toEqual(["Open"]);
    expect(reply()).toBeNull();
    expect(cardEl("Release notes")).not.toHaveTextContent("Wants to run");
    expect(cardEl("Release notes").querySelector(".place .is-down")).toHaveTextContent("vm");
  });

  test("filters by project and harness, and searches", async () => {
    const { user } = await openDash();
    const filters = () => within(dash().getByRole("toolbar", { name: "Filters" }));
    // The project is a menu however few there are, beside the others.
    await user.click(await waitFor(() => filters().getByRole("button", { name: "Any project" })));
    await user.click(await screen.findByRole("menuitemradio", { name: "acme-art.shop" }));
    await waitFor(() => expect(filters().getByRole("button", { name: "acme-art.shop" })).toHaveClass("is-on"));
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
    await waitFor(() => expect(card("Web client parity")).toBeNull());
    expect(count("Needs you")).toHaveTextContent(/^0$/);
    expect(laneEl("Needs you")).toHaveTextContent("Nothing waiting");
    await user.click(filters().getByRole("button", { name: "acme-art.shop" }));
    await user.click(await screen.findByRole("menuitemradio", { name: "Any project" }));
    await waitFor(() => expect(card("Web client parity")).not.toBeNull());

    await user.click(filters().getByRole("button", { name: "Any harness" }));
    await user.click(await screen.findByRole("menuitemradio", { name: /OpenCode/ }));
    await waitFor(() => expect(card("Product photos")).not.toBeNull());
    await waitFor(() => expect(card("Checkout copy")).toBeNull());
    await user.click(filters().getByRole("button", { name: "OpenCode" }));
    await user.click(await screen.findByRole("menuitemradio", { name: /Any harness/ }));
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
    await waitFor(() => expect(notices()).toHaveTextContent(/Paused\s*tesla-news: check the last run/));
    await waitFor(() => expect(notices()).toHaveTextContent("vendetta.toml waits for you to trust its folder"));
  });

  test("a worker an install left on its old build asks for a restart, first among the notices", async () => {
    await openDash();
    const notices = () => dash().getByRole("list", { name: "Notices" });
    await waitFor(() => expect(notices()).toHaveTextContent(/Paused\s*tesla-news: check the last run/));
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
    await user.click(await waitFor(() => mutedToggle().getByRole("radio", { name: "Show muted" })));
    await user.click(await waitFor(() => filters().getByRole("button", { name: "Any team" })));
    await user.click(await screen.findByRole("menuitemradio", { name: "Docs lead" }));
    // Docs lead, its members, and its sub-manager's members, in any project.
    await waitFor(() => expect(card("Checkout copy")).toBeNull());
    for (const title of ["Docs lead", "Changelog sweep", "API reference lead", "Endpoint examples", "Error codes table"]) expect(card(title)).not.toBeNull();
    expect(card("Web client parity")).toBeNull();
    // With a project: only the team's agents in it.
    await user.click(filters().getByRole("button", { name: "Any project" }));
    await user.click(await screen.findByRole("menuitemradio", { name: "docs-site" }));
    await waitFor(() => expect(card("Changelog sweep")).toBeNull());
    expect(card("Endpoint examples")).not.toBeNull();
    expect(within(active()!).getByText("Team: Docs lead")).toBeInTheDocument();
    expect(within(active()!).getByText("Project: docs-site")).toBeInTheDocument();
    // Kept on this device.
    await reloadApp();
    await waitFor(() => expect(mutedToggle().getByRole("radio", { name: "Show muted" })).toHaveAttribute("aria-checked", "true"));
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
    await user.click(await waitFor(() => mutedToggle().getByRole("radio", { name: "Show muted" })));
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

  test("sorts agents by last reply newest first without jumping on non-reply activity", async () => {
    await openDash();
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
    const base = Date.now();
    await mock(`/say?topic=t4&ts=${base + 100}&text=Older%20finished%20reply`);
    await mock(`/say?topic=t5&ts=${base + 200}&text=Newer%20finished%20reply`);
    await waitFor(() => {
      const order = laneCardNames("Ready");
      expect(order.indexOf("Product photos")).toBeLessThan(order.indexOf("Checkout copy"));
    });

    // Updating Checkout copy's non-reply activity (todo) does not jump it over Product photos.
    await mock("/todo?topic=t4&done=2&total=3");
    await waitFor(() => expect(cardEl("Checkout copy").querySelector(".dash-todo")).toHaveTextContent(/^2\/3$/));
    const afterActivity = laneCardNames("Ready");
    expect(afterActivity.indexOf("Product photos")).toBeLessThan(afterActivity.indexOf("Checkout copy"));

    // Once Checkout copy lands a newer reply, it moves to the top of Ready.
    await mock(`/say?topic=t4&ts=${base + 300}&text=Brand%20new%20copy%20draft%20ready`);
    await waitFor(() => {
      const order = laneCardNames("Ready");
      expect(order[0]).toBe("Checkout copy");
    });
  });

  test("prunes stale filter keys, expands latest reply inline, and sends an inline reply", async () => {
    localStorage.setItem("ui:dashboard:overview:filter", JSON.stringify({ query: "", facets: { level: ["top"] } }));
    const sends = sentFrames(["send"]);
    const { user } = await openDash();
    // Stale `"level"` key from older client versions does not hide cards.
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());

    // Long reply gets a Read more toggle that expands and collapses in place.
    const longReply = "Updated the hero headline, pricing comparison copy, and checkout guarantee badge so customers immediately see free returns.";
    await mock(`/say?topic=t4&text=${encodeURIComponent(longReply)}`);
    await waitFor(() => expect(cardEl("Checkout copy")).toHaveTextContent("Updated the hero headline"));
    await waitFor(() => expect(within(cardEl("Checkout copy")).getByRole("button", { name: "Read more" })).toBeInTheDocument());
    await user.click(within(cardEl("Checkout copy")).getByRole("button", { name: "Read more" }));
    expect(cardEl("Checkout copy").querySelector(".dash-card__opened")).toHaveTextContent(longReply);
    await user.click(within(cardEl("Checkout copy")).getByRole("button", { name: "Show less" }));
    expect(cardEl("Checkout copy").querySelector(".dash-card__opened")).toBeNull();

    // Inline reply composer sends to that agent's topic without leaving Overview.
    await user.click(within(cardEl("Checkout copy")).getByRole("button", { name: "Reply to Checkout copy" }));
    const input = await within(cardEl("Checkout copy")).findByRole("textbox", { name: "Message to Checkout copy" });
    await user.type(input, "Ship that headline");
    await user.click(within(cardEl("Checkout copy")).getByRole("button", { name: "Send" }));
    await poll(() => sends.length, (n) => expect(n).toBe(1));
    expect(sends[0]).toMatchObject({ type: "send", topic: "t4", text: "Ship that headline" });
    expect(location.hash).toBe("#/p/dashboard/overview");
  });

  test("manages agents from Overview cards (pin, mute, rename, restart, delete, open project, new agent)", async () => {
    const agentsFrames = sentFrames(["agents"]);
    const { user } = await openDash();
    const openMenu = async (title: string) => {
      await user.click(await waitFor(() => within(cardEl(title)).getByRole("button", { name: `Actions for ${title}` })));
      return screen.findByRole("menu");
    };

    // Pin Checkout copy -> mark shows on card and set_pin request is sent.
    await user.click(within(await openMenu("Checkout copy")).getByRole("menuitem", { name: "Pin" }));
    await poll(() => agentsFrames.some((f) => f.action === "pin"), (ok) => expect(ok).toBe(true));
    await waitFor(() => expect(cardEl("Checkout copy").querySelector('[aria-label="Pinned"]')).not.toBeNull());

    // Mute Checkout copy -> disappears under Hide muted, returns when Show muted is picked.
    await user.click(within(await openMenu("Checkout copy")).getByRole("menuitem", { name: "Mute" }));
    await poll(() => agentsFrames.some((f) => f.action === "mute"), (ok) => expect(ok).toBe(true));
    await waitFor(() => expect(card("Checkout copy")).toBeNull());
    await user.click(mutedToggle().getByRole("radio", { name: "Show muted" }));
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
    // Unmute is disabled until the server answers the Mute, as for the owner.
    const menu = await openMenu("Checkout copy");
    const unmute = await waitFor(() => {
      const item = within(menu).getByRole("menuitem", { name: "Unmute" });
      expect(item).not.toHaveAttribute("aria-disabled", "true");
      expect(item).not.toBeDisabled();
      return item;
    });
    await user.click(unmute);
    await waitFor(() => expect(cardEl("Checkout copy").querySelector('[aria-label="Muted"]')).toBeNull());

    // Rename dialog opens from card menu.
    await user.click(within(await openMenu("Checkout copy")).getByRole("menuitem", { name: "Rename…" }));
    await screen.findByRole("dialog", { name: "Rename agent" });
    await user.keyboard("{Escape}");

    // Restart offers confirmation for a running agent (Web client parity), or acts directly for idle ones.
    await user.click(within(await openMenu("Web client parity")).getByRole("menuitem", { name: /^Restart/ }));
    await screen.findByRole("dialog", { name: "Restart Web client parity?" });
    await user.keyboard("{Escape}");

    // Ended card Delete conversation confirmation.
    await user.click(within(await openMenu("Personal coach")).getByRole("menuitem", { name: "Delete conversation" }));
    await screen.findByRole("dialog", { name: "Delete Personal coach?" });
    await user.keyboard("{Escape}");

    // New agent in project opens its form with project selected.
    await user.click(within(await openMenu("Checkout copy")).getByRole("menuitem", { name: "New agent in acme-art.shop" }));
    const newChatDialog = await screen.findByRole("dialog", { name: "New agent" });
    await waitFor(() => expect(newChatDialog).toHaveTextContent("acme-art.shop"));
    await user.keyboard("{Escape}");

    // Open project navigates to the agent's project.
    await user.click(within(await openMenu("Checkout copy")).getByRole("menuitem", { name: "Open project" }));
    await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  });

  test("a shared agent's card opens its sharer's project, and starts an agent there", async () => {
    const creates = agentsSent("create");
    const { user } = await openApp("#/p/dashboard/overview", { ...DESKTOP, before: () => mock("/sharing?on") });
    try {
      const menu = async (name: string | RegExp) => {
        await user.click(await waitFor(() => within(cardEl("Meal plan")).getByRole("button", { name: "Actions for Meal plan" })));
        await user.click(await screen.findByRole("menuitem", { name }));
      };
      await menu(/^New agent in .* · Ana$/);
      await poll(() => creates.length, (n) => expect(n).toBe(1));
      expect(creates[0]).toMatchObject({ group: expect.stringMatching(/^g-peer-ana-/) });
      go("#/p/dashboard/overview");
      await menu("Open project");
      await waitFor(() => expect(decodeURIComponent(location.hash)).toMatch(/^#\/project\/.* · Ana$/));
    } finally {
      await mock("/sharing?off");
    }
  });

  test("opens Projects management subpage and pins, opens, or starts an agent in a project", async () => {
    const actions = sentFrames(["ui_action"]);
    const { user } = await openDash();
    await user.click(await waitFor(() => dash().getAllByRole("button", { name: "Projects" })[0]));
    await waitFor(() => expect(location.hash).toBe("#/p/dashboard/projects"));
    const page = () => screen.getByRole("main", { name: "Projects" });
    await waitFor(() => expect(within(page()).getByRole("heading", { level: 1, name: "Projects" })).toBeInTheDocument());
    const shopRow = () => within(page()).getByRole("button", { name: /^acme-art\.shop / });
    const shopActions = () => within(page()).getByRole("button", { name: "Actions for acme-art.shop" });
    expect(shopRow()).toBeInTheDocument();

    // Pin acme-art.shop on Projects subpage.
    await user.click(shopActions());
    await user.click(await screen.findByRole("menuitem", { name: "Pin project" }));
    await poll(() => actions.some((f) => f.plugin === "dashboard" && f.page === "projects"), (ok) => expect(ok).toBe(true));
    await waitFor(() => expect(shopRow()).toHaveTextContent("Pinned"));

    // Start new agent in acme-art.shop from Projects row actions.
    await user.click(shopActions());
    await user.click(await screen.findByRole("menuitem", { name: "New agent here" }));
    const projectNewChat = await screen.findByRole("dialog", { name: "New agent" });
    await waitFor(() => expect(projectNewChat).toHaveTextContent("acme-art.shop"));
    await user.keyboard("{Escape}");

    // Open project from Projects row.
    await user.click(shopActions());
    await user.click(await screen.findByRole("menuitem", { name: "Open project" }));
    await waitFor(() => expect(location.hash).toBe("#/project/acme-art.shop"));
  });
});

describe("phone", () => {
  test("a page opened by its address has one way back: the shell's, to the page its own names", async () => {
    const { user } = await openApp("#/p/dashboard/projects", PHONE);
    const page = await waitFor(() => within(screen.getByRole("main", { name: "Projects" })));
    await waitFor(() => expect(page.getByRole("button", { name: "New agent" })).toBeInTheDocument());
    expect(page.queryByRole("button", { name: "Overview" })).toBeNull();
    await user.click(screen.getByRole("link", { name: "Back" }));
    await waitFor(() => expect(location.hash).toBe("#/p/dashboard/overview"));
  });

  /** A phone's overview, opened from the chat list. */
  async function openOverview() {
    const app = await openApp("#/p/dashboard/overview", PHONE);
    await doAction(app.user, "Overview");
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
      expect(shown[0]).toMatch(/^Needs you\s*3$/);
      expect(shown[1]).toMatch(/^Working\s*\d+$/);
      expect(shown[2]).toMatch(/^Ready\s*\d+$/);
      expect(shown[3]).toMatch(/^Ended\s*\d+$/);
    });
    expect(tabs().getByRole("tab", { name: /Needs you/ })).toHaveAttribute("aria-selected", "true");
    expect(card("Fix the HUD resize")).not.toBeNull();
    await waitFor(() => expect(dash().getByRole("region", { name: "Coming up" })).toHaveTextContent("daily-health-check"));

    // Its pages hold every lane's cards; which a tab scrolls to is layout.
    expect(card("Web client parity")).not.toBeNull();

    // The filter sheet narrows to a project.
    await user.click(dash().getByRole("button", { name: "Filter" }));
    await user.click(await waitFor(() => within(screen.getByRole("dialog", { name: "Filter" })).getByRole("button", { name: "Any project" })));
    await user.click(await screen.findByRole("menuitemradio", { name: "acme-art.shop" }));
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
    await user.click(await waitFor(() => sheet().getByRole("radio", { name: "Show muted" })));
    await user.click(await waitFor(() => sheet().getByRole("button", { name: "Any team" })));
    await user.click(await screen.findByRole("menuitemradio", { name: "Docs lead" }));
    await user.click(await waitFor(() => sheet().getByRole("button", { name: "Any project" })));
    await user.click(await screen.findByRole("menuitemradio", { name: "docs-site" }));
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
    await user.click(await waitFor(() => sheet().getByRole("radio", { name: "Show muted" })));
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Filter" })).toBeNull());
    await user.click(tabs().getByRole("tab", { name: /Ready/ }));
    await user.pointer({ keys: "[MouseRight]", target: await waitFor(() => cardEl("API reference lead")) });
    await user.click(await screen.findByRole("menuitem", { name: "Show team" }));
    await waitFor(() => expect(card("Docs lead")).toBeNull());
    expect(card("Endpoint examples")).not.toBeNull();
  });
});
