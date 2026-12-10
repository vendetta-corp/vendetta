// The apps plugin's pages against the mock's (docs/dev/plans/marketplace.md): the Apps
// page with its apps in use, marketplace tiles, source filter, and search; an app's page,
// whose Send to an agent puts its draft in a picked chat; Remove for one's own app; Save as
// app on a page an agent sent; and Add source. What runs inside an app's frame (an instance
// beside its chat, live state, previews, Preview) needs a browser: e2e/apps.spec.ts.
import { describe, expect, test } from "vitest";
import { all, mock, openApp, screen, waitFor, within } from "../test/app";

const apps = () => within(screen.getByRole("main", { name: "Apps" }));
const gymLog = () => within(screen.getByRole("main", { name: "Gym log" }));
const DRAFT = 'Use the Vendetta app vendetta/gym-log ("Gym log") for this: run "vendetta apps use vendetta/gym-log" and follow its notes.';
const texts = (selector: string, root: ParentNode) => all(selector, root).map((el) => el.textContent?.trim());

for (const size of [
  { name: "wide", width: 1440, height: 900 },
  { name: "narrow", width: 390, height: 844 },
]) {
  describe(size.name, () => {
    const narrow = size.name === "narrow";
    const open = (route: string) => openApp(route, { width: size.width, height: size.height });

    async function openApps() {
      const app = await open("#/p/apps/apps");
      await waitFor(() => expect(apps().getByRole("heading", { name: "Apps", level: 1 })).toBeInTheDocument());
      return app;
    }
    const market = () => apps().getByRole("region", { name: "Marketplace" });
    const tiles = () => all(".ui-grid > .ui-row", market());

    test(`the Apps page lists apps in use, the marketplace, and sources, narrowed by source and search (${size.name})`, async () => {
      const { user } = await openApps();
      if (!narrow) expect(all(".sidebar .nav-item").some((el) => el.textContent?.includes("Apps"))).toBe(true);
      const inUse = () => apps().getByRole("region", { name: "In use" });
      await waitFor(() => expect(all(".ui-row--actions", inUse())).toHaveLength(2));
      // Newest use first: the app's name, under it the page's title, its agent and project; the age at the end.
      const [first, second] = all(".ui-row--actions", inUse());
      expect(first.querySelector(".ui-row__title")).toHaveTextContent(/^Gym log$/);
      expect(first.querySelector(".ui-row__text")).toHaveTextContent(/^Training coach · peak-coach$/);
      expect(second.querySelector(".ui-row__text")).toHaveTextContent(/^Release 0\.9 · Release notes · vendetta$/);
      expect(second).toHaveTextContent("Update available");
      await waitFor(() => expect(tiles()).toHaveLength(18));
      // By source: Yours, then Vendetta, then ana.
      expect(texts(".ui-text.is-kicker", market())).toEqual(["Yours", "Vendetta", "ana"]);
      const grids = all(".ui-grid", market());
      expect(all(".ui-row", grids[0])).toHaveLength(2);
      expect(all(".ui-row", grids[0])[0]).toHaveTextContent("Cool-down stretches");
      expect(all(".ui-row", grids[1])).toHaveLength(14);
      // A card shows its summary under its name.
      const tile = all(".ui-row", market()).find((el) => el.textContent?.includes("Gym log"))!;
      expect(tile.querySelector(".ui-row__text")).toHaveTextContent(/^Log a session set by set; rest timers and the session sent to your trainer\.$/);
      expect(apps().getByRole("region", { name: "Sources" })).toHaveTextContent("The index did not load: 404 Not Found");

      if (narrow) {
        await user.click(apps().getByRole("button", { name: "Filter" }));
        const filter = () => within(screen.getByRole("dialog", { name: "Filter" }));
        await user.click(await waitFor(() => filter().getByRole("button", { name: "ana" })));
        await user.click(filter().getByRole("button", { name: "Close" }));
      } else {
        await user.click(within(apps().getByRole("toolbar", { name: "Filters" })).getByRole("button", { name: "ana" }));
      }
      await waitFor(() => expect(tiles()).toHaveLength(2));
      expect(texts(".ui-text.is-kicker", market())).toEqual(["ana"]);
      await user.type(apps().getByRole("searchbox", { name: "Search apps" }), "cards");
      await waitFor(() => expect(tiles()).toHaveLength(1));
      expect(market()).toHaveTextContent("Language cards");
    });

    test(`an app's page sends its draft to a picked agent (${size.name})`, async () => {
      const { user } = await openApps();
      await user.click(await waitFor(() => all(".ui-row", market()).find((el) => el.textContent?.includes("Gym log"))!));
      await waitFor(() => expect(gymLog().getByRole("heading", { name: "Gym log", level: 1 })).toBeInTheDocument());
      const main = () => screen.getByRole("main", { name: "Gym log" });
      await waitFor(() => expect(main()).toHaveTextContent("vendetta/gym-log"));
      expect(main()).toHaveTextContent(/Version \d+\.\d+\.\d+/);
      // What it does is the summary; the agent's notes and the files wait, closed.
      expect(gymLog().getByRole("region", { name: "What it does" })).toHaveTextContent("Log a session set by set");
      const notes = () => gymLog().getByRole("region", { name: "Notes for the agent" });
      const files = () => gymLog().getByRole("region", { name: "Files" });
      expect(within(notes()).getByRole("button", { name: "Notes for the agent" })).toHaveAttribute("aria-expanded", "false");
      expect(files()).not.toHaveTextContent("app.js");
      await user.click(within(files()).getByRole("button", { name: "Files" }));
      await waitFor(() => expect(files()).toHaveTextContent(/app\.js\d+\.\d KiB/));
      await user.click(within(notes()).getByRole("button", { name: "Notes for the agent" }));
      await waitFor(() => expect(notes()).toHaveTextContent("The state"));
      await user.click(gymLog().getByRole("button", { name: "Send to an agent" }));
      const dialog = () => within(screen.getByRole("dialog", { name: "Send to agent" }));
      await user.type(await waitFor(() => dialog().getByRole("textbox", { name: "Find a chat" })), "parity");
      await user.click(await waitFor(() => within(dialog().getByRole("list", { name: "Live chats" })).getByRole("listitem")));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "Send to agent" })).toBeNull());
      await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t1$/));
      await waitFor(() => expect(screen.getByRole("textbox", { name: "Message" })).toHaveTextContent(DRAFT));
    });

    test(`one of your own apps shows the chat that added it, and Remove takes it out (${size.name})`, async () => {
      const { user } = await openApps();
      await user.click(await waitFor(() => all(".ui-row", market()).find((el) => el.textContent?.includes("Cool-down stretches"))!));
      const mine = () => screen.getByRole("main", { name: "Cool-down stretches" });
      await waitFor(() => expect(mine()).toHaveTextContent("local/stretches"));
      expect(mine()).toHaveTextContent("Yours");
      await waitFor(() => expect(all(".ui-row", mine()).find((el) => el.textContent?.includes("Added by"))).toHaveTextContent("Training coach"));
      await user.click(within(mine()).getByRole("button", { name: "Remove" }));
      const confirm = await waitFor(() => screen.getAllByRole("dialog").find((el) => el.textContent?.includes("Remove Cool-down stretches from your apps?"))!);
      await user.click(within(confirm).getByRole("button", { name: "Remove" }));
      await waitFor(() => expect(all(".ui-row", all(".ui-grid", market())[0])).toHaveLength(1));
    });

    test(`a page an agent sent offers Save as app, which drafts the ask in its chat (${size.name})`, async () => {
      const { user } = await open("#/view/2026-10-31-training-log");
      const view = () => within(screen.getByRole("main", { name: "Training log" }));
      await user.click(await waitFor(() => view().getByRole("button", { name: "Save as app" })));
      const draft = 'Save the page "Training log" (2026-10-31-training-log) as an app in my marketplace: run "vendetta apps add --from-page 2026-10-31-training-log", fill its agent notes, and check it.';
      const chat = () => view().getByRole("complementary", { name: "Chat" });
      await waitFor(() => expect(within(chat()).getByRole("textbox", { name: "Message" })).toHaveTextContent(draft));
      // Nothing was sent.
      expect(all(".message--owner", chat()).filter((el) => el.textContent?.includes("Save the page"))).toHaveLength(0);
    });

    test(`Add source asks for a name, an index URL, and whether to review each app, and sends them (${size.name})`, async () => {
      const { user } = await openApps();
      await user.click(await waitFor(() => apps().getByRole("button", { name: "Add source" })));
      const dialogEl = () => screen.getByRole("dialog", { name: "Add a source" });
      const dialog = () => within(dialogEl());
      await waitFor(() => expect(dialogEl()).toHaveTextContent("Agents will follow the notes of this source's apps."));
      await user.type(dialog().getByRole("textbox", { name: "Name" }), "lee");
      await user.type(dialog().getByRole("textbox", { name: "Index URL" }), "https://lee.example/apps/index.json");
      const review = () => dialog().getByRole("switch", { name: "Review each app before agents use it" });
      expect(review()).toHaveAttribute("aria-checked", "false");
      await user.click(review());
      await waitFor(() => expect(review()).toHaveAttribute("aria-checked", "true"));
      await user.click(dialog().getByRole("button", { name: "Add" }));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "Add a source" })).toBeNull());
      const sources = () => apps().getByRole("region", { name: "Sources" });
      await waitFor(() => expect(sources()).toHaveTextContent("https://lee.example/apps/index.json"));
      const actions = JSON.parse(await mock("/ui-actions")) as { plugin: string }[];
      expect(actions.filter((a) => a.plugin === "apps")).toEqual([{ plugin: "apps", page: "apps", node: "add-source", choice: 0, context: { fields: { name: "lee", url: "https://lee.example/apps/index.json", review: "true" } } }]);
      await waitFor(() => expect(all(".ui-row", sources()).find((el) => el.textContent?.includes("lee"))).toHaveTextContent("Reviews each app"));
    });
  });
}

test("a page_view of a page the folder no longer has says so", async () => {
  await openApp("#/view/gone-page");
  await waitFor(() => expect(screen.getAllByRole("alert").some((el) => el.textContent?.includes("No page has that name"))).toBe(true));
});

describe("phone", () => {
  test("a phone's dock keeps what fits beside New agent, and the list's ⋯ menu holds the plugins' screens past it", async () => {
    const { user } = await openApp("#/", { width: 390, height: 844 });
    const dock = () => within(screen.getByRole("navigation", { name: "Screens" }));
    await waitFor(() => expect(dock().getAllByRole("button").map((el) => el.getAttribute("aria-label"))).toEqual(["Chats", "Overview", "Apps", "Tasks", "Schedules", "Settings"]));
    await user.click(screen.getAllByRole("button", { name: "More" })[0]);
    await screen.findByRole("menuitem", { name: "Changes" });
    await user.click(screen.getByRole("menuitem", { name: "Issues" }));
    await waitFor(() => expect(location.hash).toMatch(/#\/p\/forges\/forges$/));
  });
});
