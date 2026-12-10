// The forges plugin's pages against the mock's (docs/dev/forges.md): the Issues
// page with its badge, filters, and search; an item's page and its way back; Copy link on the
// clipboard; its description and comments; New agent with the item's draft in its project; and Send to agent,
// a dialog of live chats whose pick opens with the draft after its own; and the
// same three from a row's own menu, without opening the item.
import { describe, expect, test } from "vitest";
import { all, launched, mock, openApp, poll, recordId, screen, waitFor, within } from "../test/app";

const DRAFT_HEAD = "Issue #412 in me/vendetta: Composer loses the draft when the link drops mid-send";
const URL_412 = "https://git.example.dev/me/vendetta/issues/412";

const issuesEl = () => screen.getByRole("main", { name: "Issues" });
const issues = () => within(issuesEl());
const itemEl = () => screen.getByRole("main", { name: "Issue #412" });
const item = () => within(itemEl());
const toast = () => {
  const found = document.querySelector<HTMLElement>(".toast");
  if (!found) throw new Error("no toast");
  return found;
};
const forgeActions = async () => (JSON.parse(await mock("/ui-actions")) as { plugin: string }[]).filter((a) => a.plugin === "forges");
/** A field's text: a textarea's value, or a rich field's text. */
const fieldText = (el: HTMLElement) => (el instanceof HTMLTextAreaElement || el instanceof HTMLInputElement ? el.value : (el.textContent ?? ""));

for (const size of [
  { name: "wide", width: 1600, height: 1000 },
  { name: "narrow", width: 390, height: 844 },
]) {
  describe(size.name, () => {
    const narrow = size.name === "narrow";

    async function openIssues(prefs: Record<string, string> = {}) {
      const opened = await openApp("#/p/forges/forges", { prefs, width: size.width, height: size.height });
      await waitFor(() => issues().getByRole("heading", { name: "Issues and pull requests" }));
      return opened;
    }

    async function openItem(prefs: Record<string, string> = {}) {
      const opened = await openIssues(prefs);
      const main = await waitFor(() => {
        const found = all(".ui-row__main", issuesEl()).find((el) => el.textContent?.includes("Composer loses the draft"));
        if (!found) throw new Error("no row");
        return found;
      });
      await opened.user.click(main);
      await waitFor(() => item().getByRole("heading", { name: "Composer loses the draft when the link drops mid-send" }));
      return opened;
    }

    test(`the Issues page lists open and closed items, narrowed by its filter and search (${size.name})`, async () => {
      const { user } = await openIssues();
      if (!narrow) {
        const nav = all(".sidebar .nav-item").find((el) => el.textContent?.includes("Issues"))!;
        await waitFor(() => expect(nav.querySelector(".nav-item__count")?.textContent?.trim()).toBe("5"));
        await waitFor(() => issues().getByText("7 open · 5 yours"));
      }
      const open = () => issues().getByRole("region", { name: "Open" });
      const closed = () => issues().queryByRole("region", { name: "Closed in the last 30 days" });
      await waitFor(() => expect(all(".ui-row", open())).toHaveLength(7));
      expect(all(".ui-row", closed()!)).toHaveLength(3);
      expect(all(".ui-row", open())[0]).toHaveTextContent("me/vendetta #412");

      if (narrow) {
        await user.click(issues().getByRole("button", { name: "Filter" }));
        const filter = () => within(screen.getByRole("dialog", { name: "Filter" }));
        await user.click(await waitFor(() => filter().getByRole("button", { name: "Pull requests" })));
        await user.click(filter().getByRole("button", { name: "Close" }));
      } else {
        await user.click(within(issues().getByRole("toolbar", { name: "Filters" })).getByRole("button", { name: "Pull requests" }));
      }
      await waitFor(() => expect(all(".ui-row", open())).toHaveLength(3));
      expect(all(".ui-row", closed()!)).toHaveLength(1);
      expect(closed()).toHaveTextContent("Merged");
      await user.type(issues().getByRole("searchbox", { name: "Search issues and pull requests" }), "backups");
      await waitFor(() => expect(all(".ui-row", open())).toHaveLength(1));
      expect(open()).toHaveTextContent("Draft");
      await waitFor(() => expect(closed()).toBeNull());

      if (!narrow) {
        await user.click(issues().getByRole("button", { name: "Refresh" }));
        await waitFor(() => expect(toast().textContent?.trim()).toBe("Refreshing"));
      }
    });

    test(`a row's menu copies its link and starts or sends to an agent without opening the item (${size.name})`, async () => {
      const { user } = await openIssues();
      const more = () => issues().getByRole("button", { name: "Actions for Composer loses the draft when the link drops mid-send" });
      const menu = () => within(screen.getByRole("menu", { name: "Composer loses the draft when the link drops mid-send" }));
      await user.click(await waitFor(() => more()));
      await waitFor(() => expect(menu().getAllByRole("menuitem").map((el) => el.textContent?.trim())).toEqual(["New agent", "Send to agent", "Copy link"]));
      await user.click(menu().getByRole("menuitem", { name: "Copy link" }));
      await waitFor(() => expect(toast().textContent?.trim()).toBe("Copied"));
      await poll(() => navigator.clipboard.readText(), (text) => expect(text).toBe(URL_412));
      expect(issues().getByRole("heading", { name: "Issues and pull requests" })).toBeInTheDocument();
      expect(await forgeActions()).toEqual([]);

      await user.click(more());
      await user.click(await waitFor(() => menu().getByRole("menuitem", { name: "New agent" })));
      const dialog = () => within(screen.getByRole("dialog", { name: "New chat" }));
      await waitFor(() => expect(dialog().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: vendetta"));
      await waitFor(() => expect(fieldText(dialog().getByRole("textbox", { name: "First message" }))).toContain(DRAFT_HEAD));
      await user.keyboard("{Escape}");
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New chat" })).toBeNull());

      await user.click(more());
      await user.click(await waitFor(() => menu().getByRole("menuitem", { name: "Send to agent" })));
      await screen.findByRole("dialog", { name: "Send to agent" });
    });

    test(`an item's page copies its link (${size.name})`, async () => {
      const { user } = await openItem();
      await waitFor(() => expect(itemEl()).toHaveTextContent("Issue #412 in me/vendetta · Open"));
      expect(itemEl()).toHaveTextContent("Opened by ana · assigned to me · bug, web");
      expect(item().getByRole("link", { name: "Open" })).toHaveAttribute("href", URL_412);
      expect(item().getByText("2. Turn on airplane mode and press Send")).toBeInTheDocument();
      expect(item().getByText("send failed: connection reset")).toHaveClass("is-mono");
      expect(itemEl()).toHaveTextContent("The latest 2 of 5");
      expect(itemEl()).toHaveTextContent("Will open a PR today.");
      await user.click(item().getByRole("button", { name: "Copy link" }));
      await waitFor(() => expect(toast().textContent?.trim()).toBe("Copied"));
      await poll(() => navigator.clipboard.readText(), (text) => expect(text).toBe(URL_412));
      expect(await forgeActions()).toEqual([]);
      if (narrow) history.back();
      else await user.click(item().getByRole("button", { name: "Back to Issues" }));
      await waitFor(() => issues().getByRole("heading", { name: "Issues and pull requests" }));
    });

    test(`New agent opens with the item's draft in its project (${size.name})`, async () => {
      const { user } = await openItem();
      await user.click(item().getByRole("button", { name: "New agent" }));
      const dialog = () => within(screen.getByRole("dialog", { name: "New chat" }));
      await waitFor(() => expect(dialog().getByRole("button", { name: /^Project: / })).toHaveAccessibleName("Project: vendetta"));
      const field = () => dialog().getByRole("textbox", { name: "First message" });
      await waitFor(() => expect(fieldText(field())).toContain(DRAFT_HEAD));
      expect(fieldText(field())).toContain(URL_412);
      await user.type(field(), " Find the cause");
      await user.click(dialog().getByRole("button", { name: /^Start in / }));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New chat" })).toBeNull());
      const last = (await launched()).at(-1)! as { project_id?: string; prompt?: string };
      expect(last.project_id).toBe(recordId("vendetta"));
      expect(last.prompt).toContain(DRAFT_HEAD);
      expect(last.prompt).toContain(URL_412);
      expect(last.prompt).toContain("Find the cause");
    });

    test(`Send to agent picks a live chat, which opens with the draft after its own (${size.name})`, async () => {
      const { user } = await openItem({ drafts: JSON.stringify({ t1: "Also look at this:" }) });
      await user.click(item().getByRole("button", { name: "Send to agent" }));
      const dialog = () => within(screen.getByRole("dialog", { name: "Send to agent" }));
      const chats = () => within(dialog().getByRole("list", { name: "Live chats" }));
      await waitFor(() => expect(chats().getAllByRole("listitem")[0]).toHaveTextContent("Master"));
      expect(chats().queryAllByRole("listitem", { name: /Health check/ })).toHaveLength(0);
      await user.type(dialog().getByRole("textbox", { name: "Find a chat" }), "parity");
      await waitFor(() => expect(chats().getAllByRole("listitem")).toHaveLength(1));
      await user.click(chats().getByRole("listitem"));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "Send to agent" })).toBeNull());
      await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t1$/));
      const field = () => screen.getByRole("textbox", { name: "Message" });
      await waitFor(() => expect(fieldText(field())).toContain("Also look at this:"));
      expect(fieldText(field())).toContain(DRAFT_HEAD);
      await poll(
        () => JSON.parse(localStorage.getItem("vendetta.drafts") ?? "{}").t1 as string | undefined,
        (draft) => {
          expect(draft?.indexOf("Also look at this:")).toBe(0);
          expect(draft).toContain(`\n\n${DRAFT_HEAD}\n${URL_412}`);
        },
      );
    });
  });
}

test("a failed host shows as a notice leading to Settings", async () => {
  const { user } = await openApp("#/p/forges/forges");
  await waitFor(() => issuesEl());
  await mock("/forges?problem=1");
  const notice = await waitFor(() => issues().getByRole("link", { name: /The token was refused/ }));
  await user.click(notice);
  await waitFor(() => expect(location.hash).toMatch(/#\/settings/));
});
