// The Overview's Show muted toggle and team trees, and Team working everywhere an agent's state
// shows, against the mock: Fix the HUD resize has one unmuted member (Web client parity) and one
// muted member (Resumed audit); Docs lead and its sub-manager API reference lead are idle while
// Endpoint examples, beneath both (all muted), runs. How a card's meta, a tree's indent, and a
// nested disclosure sit are layout: e2e/team-tree.spec.ts.
import { describe, expect, test } from "vitest";
import { strip, all, mock, openApp, poll, reloadApp, screen, waitFor, within, doAction } from "../test/app";

const dashEl = () => screen.getByRole("main", { name: "Overview" });
const dash = () => within(dashEl());
const lane = (name: string) => within(dash().getByRole("region", { name }));
const card = (title: string) => dash().queryByRole("group", { name: title });
const mutedToggle = () => within(dash().getByRole("radiogroup", { name: "Hide muted or Show muted" }));
const disclosure = (title: string) => dash().getByRole("button", { name: new RegExp(`^Team of ${title}: `) });
const tree = (title: string) => within(dash().getByRole("group", { name: `Team of ${title}` }));
const toggles = () => all(".dash-tree__toggle", dashEl());
const focused = () => document.activeElement?.getAttribute("aria-label");

describe("desktop", () => {
  const open = () => openApp("#/p/dashboard/overview", { width: 1280, height: 800 });

  test("Hide muted is active by default (including team members); Show muted reveals them and their trees", async () => {
    const { user } = await open();
    // Default is Hide muted: unmuted agents & unmuted team members show; muted members stay hidden.
    await waitFor(() => expect(mutedToggle().getByRole("radio", { name: "Hide muted" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => expect(within(lane("Working").getByRole("group", { name: "Docs lead" })).getByRole("img", { name: "Team working" })).toBeInTheDocument());
    expect(card("Web client parity")).not.toBeNull();
    expect(card("Resumed audit")).toBeNull();
    expect(card("Endpoint examples")).toBeNull();
    expect(card("Changelog sweep")).toBeNull();
    expect(card("API reference lead")).toBeNull();
    // Total team size is 2 (Fix the HUD resize manages Web client parity + Resumed audit), with Web client parity visible.
    expect(disclosure("Fix the HUD resize")).toHaveAccessibleName("Team of Fix the HUD resize: 2 members · 2 working");
    await user.click(disclosure("Fix the HUD resize"));
    await waitFor(() => expect(tree("Fix the HUD resize").getByRole("group", { name: "Web client parity" })).toBeInTheDocument());
    expect(tree("Fix the HUD resize").queryByRole("group", { name: "Resumed audit" })).toBeNull();
    await user.click(disclosure("Fix the HUD resize"));
    expect(dash().queryByRole("button", { name: /^Team of Docs lead: / })).toBeNull();
    expect(dash().queryByRole("group", { name: "Active filters" })).toBeNull();

    // Toggling Show muted reveals muted agents and their trees without clearing filters.
    await user.click(mutedToggle().getByRole("radio", { name: "Show muted" }));
    await waitFor(() => expect(mutedToggle().getByRole("radio", { name: "Show muted" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => {
      for (const title of ["Resumed audit", "Endpoint examples", "Changelog sweep", "API reference lead"]) expect(card(title)).not.toBeNull();
    });
    expect(disclosure("Fix the HUD resize")).toHaveAccessibleName("Team of Fix the HUD resize: 2 members · 2 working");

    // Docs lead's tree: four beneath it, two at work, closed until opened.
    const lead = disclosure("Docs lead");
    expect(lead).toHaveAccessibleName("Team of Docs lead: 4 members · 2 working");
    expect(lead).toHaveAttribute("aria-expanded", "false");
    await user.click(lead);
    await waitFor(() => expect(disclosure("Docs lead")).toHaveAttribute("aria-expanded", "true"));
    await waitFor(() => expect(tree("Docs lead").getByRole("group", { name: "Changelog sweep" })).toBeInTheDocument());
    expect(tree("Docs lead").getByRole("group", { name: "API reference lead" })).toBeInTheDocument();
    const subDisclosure = tree("Docs lead").getByRole("button", { name: /^Team of API reference lead: / });
    expect(subDisclosure).toHaveAccessibleName("Team of API reference lead: 2 members · 1 working");
    await user.click(subDisclosure);
    await waitFor(() => expect(tree("Docs lead").getByRole("group", { name: "API reference lead" })).toBeInTheDocument());
    expect(tree("API reference lead").getByRole("group", { name: "Endpoint examples" })).toBeInTheDocument();
    expect(tree("API reference lead").getByRole("group", { name: "Error codes table" })).toBeInTheDocument();

    // Show muted and the open trees stay on this device across a reload.
    await reloadApp();
    await waitFor(() => expect(mutedToggle().getByRole("radio", { name: "Show muted" })).toHaveAttribute("aria-checked", "true"));
    await waitFor(() => expect(tree("API reference lead").getByRole("group", { name: "Endpoint examples" })).toBeInTheDocument());

    // A search narrows the trees too; a tree with nothing passing has no disclosure.
    await user.keyboard("/");
    await waitFor(() => expect(dash().getByRole("searchbox", { name: "Search agents" })).toHaveFocus());
    await user.keyboard("Checkout");
    await waitFor(() => expect(card("Checkout copy")).not.toBeNull());
    await waitFor(() => expect(toggles()).toHaveLength(0));
    await user.clear(dash().getByRole("searchbox", { name: "Search agents" }));
    await waitFor(() => expect(disclosure("Docs lead")).toBeInTheDocument());

    // Clear keeps Show muted.
    await user.click(dash().getByRole("button", { name: "Any project" }));
    await user.click(await screen.findByRole("menuitemradio", { name: "docs-site" }));
    await user.click(await waitFor(() => within(dash().getByRole("group", { name: "Active filters" })).getByRole("button", { name: "Clear" })));
    await waitFor(() => expect(dash().queryByRole("group", { name: "Active filters" })).toBeNull());
    expect(mutedToggle().getByRole("radio", { name: "Show muted" })).toHaveAttribute("aria-checked", "true");

    // Back to Hide muted: muted members and trees disappear again.
    await user.click(mutedToggle().getByRole("radio", { name: "Hide muted" }));
    await waitFor(() => expect(card("Endpoint examples")).toBeNull());
    expect(card("Resumed audit")).toBeNull();
  });

  test("arrows reach the open trees' cards, and Space opens and closes the focused card's tree", async () => {
    const { user } = await open();
    await user.click(await waitFor(() => mutedToggle().getByRole("radio", { name: "Show muted" })));
    const lead = await waitFor(() => {
      const c = card("Docs lead");
      if (!c || !dash().queryByRole("button", { name: /^Team of Docs lead: / })) throw new Error("no tree yet");
      return c;
    });
    lead.focus();
    expect(focused()).toBe("Docs lead");
    await user.keyboard(" ");
    await waitFor(() => expect(disclosure("Docs lead")).toHaveAttribute("aria-expanded", "true"));
    await user.keyboard("{ArrowDown}");
    await poll(focused, (f) => expect(f).toBe("Changelog sweep"));
    await user.keyboard("{ArrowDown}");
    await poll(focused, (f) => expect(f).toBe("API reference lead"));
    await user.keyboard(" ");
    await waitFor(() => expect(tree("Docs lead").getByRole("button", { name: /^Team of API reference lead: / })).toHaveAttribute("aria-expanded", "true"));
    await user.keyboard("{ArrowDown}");
    await poll(focused, (f) => expect(f).toBe("Endpoint examples"));
    // Enter opens the tree card's chat.
    await user.keyboard("{Enter}");
    await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t14$/));
  });

  test("Team working names the member on the strip, which opens it, and ends with the team's work", async () => {
    const { user } = await open();
    const lead = () => {
      const found = all(".row", screen.getByRole("region", { name: "docs-site" })).find((el) => el.querySelector(".row__title")?.textContent === "Docs lead");
      if (!found) throw new Error("no Docs lead row");
      return found;
    };
    // Its state mark shows the team working.
    await waitFor(() => expect(lead().querySelector(".state-dot.is-team")).toHaveAccessibleName("Team working"));
    await user.click(lead().querySelector<HTMLElement>(".row__link") ?? lead());
    // The header draws the same mark, and the strip says it in words.
    await waitFor(() => expect(document.querySelector(".chat__head .state-dot.is-team")).not.toBeNull());
    expect(strip()).toHaveTextContent(/^Endpoint examples is working$/);
    // A member that waits for the owner is named, and is no team at work.
    await mock("/state?topic=t14&state=approval");
    await waitFor(() => expect(strip()).toHaveTextContent(/^Endpoint examples needs your approval$/));
    expect(document.querySelector(".chat__head .state-dot")).toHaveAccessibleName("Ready");
    expect(within(strip()!).getByRole("link", { name: "Endpoint examples needs your approval" })).toHaveAttribute("href", "#/topic/t14");
    await mock("/state?topic=t14&state=running");
    await waitFor(() => expect(strip()).toHaveTextContent(/^Endpoint examples is working$/));
    // Sending stays open: the manager itself is idle.
    expect(screen.getByRole("textbox", { name: /Message/ })).toHaveAttribute("contenteditable", "true");
    // The last of the tree finishes: both leads are done.
    await mock("/state?topic=t14&state=idle");
    await waitFor(() => expect(document.querySelector(".chat__head .state-dot")).toHaveAccessibleName("Ready"));
    await waitFor(() => expect(lead().querySelector(".state-dot.is-team")).toBeNull());
    expect(lead().querySelector(".state-dot")).toHaveAccessibleName("Ready");
    expect(strip()).toBeNull();
  });
});

describe("phone", () => {
  test("picks Show muted in the filter sheet and opens a tree on the Working page", async () => {
    const { user } = await openApp("#/p/dashboard/overview", { width: 390, height: 844 });
    await doAction(user, "Overview");
    await user.click(await waitFor(() => dash().getByRole("button", { name: "Filter" })));
    const sheet = () => within(screen.getByRole("dialog", { name: "Filter" }));
    await user.click(await waitFor(() => sheet().getByRole("radio", { name: "Show muted" })));
    await user.click(sheet().getByRole("button", { name: /Close/ }));
    await user.click(dash().getByRole("tab", { name: /Working/ }));
    await user.click(await waitFor(() => disclosure("Docs lead")));
    await waitFor(() => expect(tree("Docs lead").getByRole("group", { name: "API reference lead" })).toBeInTheDocument());
  });
});
