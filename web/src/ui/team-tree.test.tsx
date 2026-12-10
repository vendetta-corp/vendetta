// The Overview's level toggle and team trees, and Team working everywhere an agent's state shows,
// against the mock: Docs lead and its sub-manager API reference lead are idle while Endpoint
// examples, beneath both, runs. How a card's meta, a tree's indent, and a nested disclosure sit
// are layout: e2e/team-tree.spec.ts.
import { describe, expect, test } from "vitest";
import { all, mock, openApp, poll, reloadApp, screen, waitFor, within } from "../test/app";

const dashEl = () => screen.getByRole("main", { name: "Overview" });
const dash = () => within(dashEl());
const lane = (name: string) => within(dash().getByRole("region", { name }));
const card = (title: string) => dash().queryByRole("group", { name: title });
const level = () => within(dash().getByRole("radiogroup", { name: "All agents or Top level" }));
const disclosure = (title: string) => dash().getByRole("button", { name: new RegExp(`^Team of ${title}: `) });
const tree = (title: string) => within(dash().getByRole("group", { name: `Team of ${title}` }));
const toggles = () => all(".dash-tree__toggle", dashEl());
const focused = () => document.activeElement?.getAttribute("aria-label");

describe("desktop", () => {
  const open = () => openApp("#/", { width: 1280, height: 800 });

  test("Top level shows the agents without a manager, each manager's team as a tree it opens two levels deep", async () => {
    const { user } = await open();
    // All agents: every card, the idle lead working through its team, and no trees.
    await waitFor(() => expect(level().getByRole("radio", { name: "All agents" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => expect(within(lane("Working").getByRole("group", { name: "Docs lead" })).getByRole("img", { name: "Team working" })).toBeInTheDocument());
    expect(within(lane("Working").getByRole("group", { name: "API reference lead" })).getByRole("img", { name: "Team working" })).toBeInTheDocument();
    expect(card("Endpoint examples")).not.toBeNull();
    expect(card("Changelog sweep")).not.toBeNull();
    expect(toggles()).toHaveLength(0);

    await user.click(level().getByRole("radio", { name: "Top level" }));
    await waitFor(() => expect(level().getByRole("radio", { name: "Top level" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => { for (const title of ["Endpoint examples", "Changelog sweep", "API reference lead", "Web client parity"]) expect(card(title)).toBeNull(); });
    expect(card("Docs lead")).not.toBeNull();
    // Those needing the owner stay, members or not; a view, not a filter, so nothing to clear.
    expect(card("Fix the HUD resize")).not.toBeNull();
    expect(dash().queryByRole("group", { name: "Active filters" })).toBeNull();

    // Docs lead's tree: four beneath it, two at work, closed until opened.
    const lead = disclosure("Docs lead");
    expect(lead).toHaveAccessibleName("Team of Docs lead: 4 members · 2 working");
    expect(lead).toHaveAttribute("aria-expanded", "false");
    await user.click(lead);
    await waitFor(() => expect(disclosure("Docs lead")).toHaveAttribute("aria-expanded", "true"));
    await waitFor(() => expect(tree("Docs lead").getByRole("group", { name: "Changelog sweep" })).toBeInTheDocument());
    expect(tree("Docs lead").getByRole("group", { name: "API reference lead" })).toBeInTheDocument();
    expect(card("Endpoint examples")).toBeNull();
    expect(disclosure("API reference lead")).toHaveAccessibleName("Team of API reference lead: 2 members · 1 working");
    await user.click(disclosure("API reference lead"));
    await waitFor(() => expect(tree("API reference lead").getByRole("group", { name: "Endpoint examples" })).toBeInTheDocument());
    expect(tree("API reference lead").getByRole("group", { name: "Error codes table" })).toBeInTheDocument();

    // The view and the open trees stay on this device.
    await reloadApp();
    await waitFor(() => expect(level().getByRole("radio", { name: "Top level" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => expect(card("Endpoint examples")).not.toBeNull());

    // A search narrows the trees too; a tree with nothing passing has no disclosure.
    await user.keyboard("/");
    await waitFor(() => expect(dash().getByRole("searchbox", { name: "Search agents" })).toHaveFocus());
    await user.keyboard("Checkout");
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
    await waitFor(() => expect(toggles()).toHaveLength(0));
    await user.clear(dash().getByRole("searchbox", { name: "Search agents" }));
    await waitFor(() => expect(disclosure("Docs lead")).toBeInTheDocument());

    // Clear keeps the view.
    await user.click(dash().getByRole("button", { name: "docs-site" }));
    await user.click(await waitFor(() => within(dash().getByRole("group", { name: "Active filters" })).getByRole("button", { name: "Clear" })));
    await waitFor(() => expect(dash().queryByRole("group", { name: "Active filters" })).toBeNull());
    expect(level().getByRole("radio", { name: "Top level" })).toHaveAttribute("aria-checked", "true");

    // Back to all: no trees, every card.
    await user.click(level().getByRole("radio", { name: "All agents" }));
    await waitFor(() => expect(toggles()).toHaveLength(0));
    await waitFor(() => expect(dash().getAllByRole("group", { name: "Endpoint examples" })).toHaveLength(1));
  });

  test("arrows reach the open trees' cards, and Space opens and closes the focused card's tree", async () => {
    const { user } = await open();
    await user.click(await waitFor(() => level().getByRole("radio", { name: "Top level" })));
    const lead = await waitFor(() => { const c = card("Docs lead"); if (!c || toggles().length === 0) throw new Error("no tree yet"); return c; });
    lead.focus();
    expect(focused()).toBe("Docs lead");
    await user.keyboard(" ");
    await waitFor(() => expect(disclosure("Docs lead")).toHaveAttribute("aria-expanded", "true"));
    await user.keyboard("{ArrowDown}");
    await poll(focused, (f) => expect(f).toBe("Changelog sweep"));
    await user.keyboard("{ArrowDown}");
    await poll(focused, (f) => expect(f).toBe("API reference lead"));
    await user.keyboard(" ");
    await waitFor(() => expect(disclosure("API reference lead")).toHaveAttribute("aria-expanded", "true"));
    await user.keyboard("{ArrowDown}");
    await poll(focused, (f) => expect(f).toBe("Endpoint examples"));
    // Enter opens the tree card's chat.
    await user.keyboard("{Enter}");
    await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t14$/));
  });

  test("Team working shows in the chat list and the chat's header, and ends with the team's work", async () => {
    const { user } = await open();
    const lead = () => {
      const found = all(".row", screen.getByRole("region", { name: "docs-site" })).find((el) => el.querySelector(".row__title")?.textContent === "Docs lead");
      if (!found) throw new Error("no Docs lead row");
      return found;
    };
    await waitFor(() => expect(lead().querySelector(".row__status")).toHaveTextContent(/^Team working$/));
    // The team glyph at the mark's corner, in the running tone.
    expect(lead().querySelector(".q-mark__state .state-dot.is-team.tone-live")).not.toBeNull();
    await user.click(lead().querySelector<HTMLElement>(".row__link") ?? lead());
    await waitFor(() => expect(document.querySelector(".chat__state")).toHaveTextContent(/^Team working$/));
    // Sending stays open: the manager itself is idle.
    expect(screen.getByRole("textbox", { name: /Message/ })).toHaveAttribute("contenteditable", "true");
    // The last of the tree finishes: both leads are done.
    await mock("/state?topic=t14&state=idle");
    await waitFor(() => expect(document.querySelector(".chat__state")).toHaveTextContent(/^Ready$/));
    await waitFor(() => expect(lead().querySelector(".state-dot.is-team")).toBeNull());
  });
});

describe("phone", () => {
  test("picks Top level in the filter sheet and opens a tree on the Working page", async () => {
    const { user } = await openApp("#/", { width: 390, height: 844 });
    await user.click(screen.getAllByRole("button", { name: "Overview" })[0]);
    await user.click(await waitFor(() => dash().getByRole("button", { name: "Filter" })));
    const sheet = () => within(screen.getByRole("dialog", { name: "Filter" }));
    await user.click(await waitFor(() => sheet().getByRole("radio", { name: "Top level" })));
    await user.click(sheet().getByRole("button", { name: /Close/ }));
    await user.click(dash().getByRole("tab", { name: /Working/ }));
    await user.click(await waitFor(() => disclosure("Docs lead")));
    await waitFor(() => expect(tree("Docs lead").getByRole("group", { name: "API reference lead" })).toBeInTheDocument());
  });
});
