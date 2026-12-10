// People against the shared fixture (fixtures/kit/people_overview.json, through
// mock/people.ts): Ana live with a project shared each way, Boris whose address
// needs fixing, Cleo offline and behind, Dana being set up. The list, Everyone,
// a person, Connect a device, the Fix sheet, and adding someone; on a desktop
// and at phone width. How a person's sections stack or sit side by side, and where
// the QR sits, are layout: left out.
import { describe, expect, test } from "vitest";
import { all, go, mock, openApp, poll, reloadApp, screen, sentFrames, waitFor, within } from "../test/app";

type Size = { width?: number; height?: number };

/** Opens the app with sharing on, after the mock paths in `setup`. */
const open = (route = "#/people", setup: string[] = [], size: Size = {}) =>
  openApp(route, {
    ...size,
    before: async () => {
      await mock("/sharing?on");
      for (const path of setup) await mock(path);
    },
  });

const list = () => within(screen.getByRole("navigation", { name: "People" }));
const rowOf = (name: string) => list().getByRole("button", { name: new RegExp(`^${name}\\b`) });
const sheetEl = () => all("dialog[open]").at(-1)!;
const sheet = () => within(sheetEl());
const article = (name: string) => screen.getByRole("article", { name });
const clipboard = () => navigator.clipboard.readText();

for (const phone of [false, true]) {
  describe(phone ? "at phone width" : "on a desktop", () => {
    const size: Size = phone ? { width: 390, height: 844 } : {};

    test("People sits in the sidebar; You and Everyone on top, then each person's dot and line", async () => {
      const { user } = await open("#/", [], size);
      // A phone's Advanced dock is full: People is in the home's ⋯ menu.
      if (phone) {
        await user.click(within(document.querySelector<HTMLElement>(".sidebar__head")!).getByRole("button", { name: "More" }));
        await user.click(await screen.findByRole("menuitem", { name: "Sharing" }));
      } else await user.click(within(document.querySelector<HTMLElement>(".sidebar__nav")!).getByRole("button", { name: "Sharing" }));
      await waitFor(() => expect(location.hash).toMatch(/#\/people$/));
      await waitFor(() => expect(rowOf("You")).toHaveTextContent("3 projects · 1 shared with Ana"));
      expect(rowOf("Everyone")).toHaveTextContent("writing-plans");
      expect(rowOf("Ana")).toHaveTextContent("Claude · Git · Voice · 4 more · 2 projects");
      expect(rowOf("Boris")).toHaveTextContent("Address not live yet");
      expect(rowOf("Cleo")).toHaveTextContent("Offline");
      expect(rowOf("Dana")).toHaveTextContent("Setting up");
      // Their state is a dot: green for Ana, yellow for the address to fix, grey offline.
      expect(rowOf("Ana").querySelector(".people-dot")).toHaveClass("is-live");
      expect(rowOf("Boris").querySelector(".people-dot")).toHaveClass("is-ask");
      expect(rowOf("Cleo").querySelector(".people-dot")).toHaveClass("is-off");
    });

    test("a person: status, account, the address with Copy and Connect, projects both ways, Sharing, and their settings", async () => {
      const { user } = await open("#/people/ana", [], size);
      const ana = await screen.findByRole("article", { name: "Ana" });
      await waitFor(() => expect(ana.querySelector(".person-head__status")).toHaveTextContent(/^Online · GitHub ana-k$/));
      expect(ana.querySelector(".person-address__url")).toHaveTextContent(/^vendetta-ana\.example\.ts\.net$/);
      await user.click(within(ana).getByRole("button", { name: "Copy" }));
      await poll(clipboard, (text) => expect(text).toBe("https://vendetta-ana.example.ts.net/"));
      // No port address and no tailnet notes on a live person.
      expect(within(ana).queryAllByText(/:8745|tailnet|policy/i)).toHaveLength(0);
      expect(within(ana).queryByRole("button", { name: "Update" })).toBeNull();
      const projects = within(ana.querySelector<HTMLElement>(".person-projects")!);
      expect(projects.getByRole("button", { name: /pinebox/ })).toHaveTextContent("Ana’s · shared with you");
      expect(projects.getByRole("button", { name: /groceries/ })).toHaveTextContent("Ana’s");
      expect(projects.getByRole("button", { name: /vendetta/ })).toHaveTextContent("Yours · Ana can open it");
      const sharing = within(within(ana).getByRole("region", { name: "Sharing" }));
      for (const name of ["Claude", "Git", "Voice"]) expect(sharing.getByRole("switch", { name })).toBeChecked();
      expect(sharing.getByRole("button", { name: "Skills: 2" })).toHaveTextContent("humanizer · 1 from Everyone");
      expect(sharing.getByRole("button", { name: "Passwords: 2" })).toHaveTextContent("Team, GitHub PAT");
      expect(within(ana).getByRole("switch", { name: "Their own Master" })).toBeChecked();
      expect(within(ana).getByRole("button", { name: "Remove Ana" })).toBeInTheDocument();
      if (phone) {
        await user.click(document.querySelector<HTMLElement>(".back-link")!);
        await waitFor(() => expect(location.hash).toMatch(/#\/people$/));
      } else {
        expect(screen.getByRole("navigation", { name: "People" })).toBeInTheDocument();
      }
    });

    test("Connect a device: the address, a code, its QR, New code, and Copy invite", async () => {
      const sent = sentFrames(["people"]);
      const { user } = await open("#/people/ana", [], size);
      await user.click(await screen.findByRole("button", { name: "Connect a device" }));
      await waitFor(() => expect(sheet().getByLabelText("Code", { exact: true })).toHaveTextContent(/^K7Q-2MX$/));
      expect(sheet().getByText("vendetta-ana.example.ts.net", { exact: true })).toBeInTheDocument();
      expect(sheet().getByRole("img", { name: "Pairing QR code" })).toBeInTheDocument();
      await user.click(sheet().getByRole("button", { name: "Copy invite" }));
      await screen.findByText("Invite copied");
      await poll(clipboard, (text) => expect(text).toBe("Open https://vendetta-ana.example.ts.net/ and enter K7Q-2MX."));
      const connects = () => [...sent].filter((f) => f.action === "connect").length;
      const before = connects();
      expect(before).toBeGreaterThan(0);
      await user.click(sheet().getByRole("button", { name: "New code" }));
      await poll(connects, (n) => expect(n).toBe(before + 1));
    });

    test("an address to fix is one row; its sheet lists the steps unnumbered, with Open and Copy", async () => {
      const { user } = await open("#/people/boris", [], size);
      const boris = await screen.findByRole("article", { name: "Boris" });
      await waitFor(() => expect(boris.querySelector(".person-head__status")).toHaveTextContent(/^Address not live yet$/));
      await user.click(within(boris.querySelector<HTMLElement>(".person-fix")!).getByRole("button", { name: "Fix" }));
      await waitFor(() => expect(sheet().getByRole("heading", { name: "Fix Boris's address" })).toBeInTheDocument());
      expect(all(".q-grow__title", sheetEl()).map((el) => el.textContent)).toEqual(["Define the service in Tailscale", "Approve this computer as its host", "Or approve every name at once"]);
      expect(sheet().getAllByRole("link", { name: "Open" })[0]).toHaveAttribute("href", "https://login.tailscale.com/admin/services/new?name=vendetta-boris");
      expect(sheet().queryAllByText(/^\d|Step \d/)).toHaveLength(0);
      await user.click(sheet().getByRole("button", { name: "Copy" }));
      await screen.findByText("Policy snippet copied");
      expect(sheet().getByText("Boris can use host.example.ts.net:8745 until then; Connect a device shows it.")).toBeInTheDocument();
      // Approved: the row goes.
      await mock("/people/address?name=boris&state=live");
      await user.keyboard("{Escape}");
      await waitFor(() => expect(article("Boris").querySelector(".person-fix")).toBeNull());
      await waitFor(() => expect(article("Boris").querySelector(".person-head__status")).toHaveTextContent(/^Online$/));
    });

    test("an offline person who runs an old build offers Update, and no Connect", async () => {
      const { user } = await open("#/people/cleo", [], size);
      const cleo = await screen.findByRole("article", { name: "Cleo" });
      await waitFor(() => expect(cleo.querySelector(".person-head__status")).toHaveTextContent(/^Offline$/));
      expect(within(cleo).getByRole("button", { name: "Connect a device" })).toBeDisabled();
      await user.click(within(cleo).getByRole("button", { name: "Update" }));
      await waitFor(() => expect(within(article("Cleo")).queryByRole("button", { name: "Update" })).toBeNull(), { timeout: 15_000 });
    });

    test("Add person: a name, one progress line, then the Connect card; they're on the list", async () => {
      const { user } = await open("#/people", [], size);
      await user.click(await screen.findByRole("button", { name: "Add person" }));
      const add = () => sheet().getByRole("button", { name: "Add" });
      const name = () => sheet().getByLabelText("Name", { exact: true });
      // A name only; someone already here is refused whatever the case.
      await waitFor(() => expect(sheetEl().querySelectorAll("input")).toHaveLength(1));
      await user.type(name(), "ANA");
      await waitFor(() => expect(sheet().getByText("Someone is already called that.")).toBeInTheDocument());
      expect(add()).toBeDisabled();
      await user.clear(name());
      await user.type(name(), "Eve Lin");
      await user.click(add());
      await waitFor(() => expect(sheet().getByRole("heading", { name: "Setting up Eve Lin" })).toBeInTheDocument());
      expect(sheetEl().querySelector(".add-progress__bar")).not.toBeNull();
      await waitFor(() => expect(sheet().getByRole("heading", { name: "Eve Lin is ready" })).toBeInTheDocument(), { timeout: 30_000 });
      expect(sheet().getByLabelText("Code", { exact: true })).toBeInTheDocument();
      expect(sheet().getByText("vendetta-eve-lin.example.ts.net", { exact: true })).toBeInTheDocument();
      expect(document.querySelector(".toast--error")).toBeNull();
      await user.click(sheet().getByRole("button", { name: "Done" }));
      await waitFor(() => expect(location.hash).toMatch(/#\/people\/eve-lin$/));
      const eve = within(await screen.findByRole("article", { name: "Eve Lin" }));
      await waitFor(() => { for (const n of ["Claude", "Git", "Voice"]) expect(eve.getByRole("switch", { name: n })).toBeChecked(); });
    }, 60_000);
  });
}

test("a failing add says where it stopped, with Retry and the details behind a tap", async () => {
  const { user } = await open("#/people", ["/sharing/job-fail?step=image"]);
  await user.click(await screen.findByRole("button", { name: "Add person" }));
  await user.type(await waitFor(() => sheet().getByLabelText("Name", { exact: true })), "Fay");
  await user.click(sheet().getByRole("button", { name: "Add" }));
  await waitFor(() => expect(sheet().getByText(/^Stopped at:/)).toBeInTheDocument(), { timeout: 30_000 });
  expect(sheetEl().querySelector(".job__error")).toBeNull();
  await user.click(sheet().getByRole("button", { name: "Details" }));
  await waitFor(() => expect(sheet().getByText(/podman build: no space left on device/)).toBeInTheDocument());
  await user.click(sheet().getByRole("button", { name: "Retry" }));
  await waitFor(() => expect(sheet().getByRole("heading", { name: "Fay is ready" })).toBeInTheDocument(), { timeout: 30_000 });
}, 60_000);

test("Everyone: one Sharing list for every person and sandbox project", async () => {
  await open("#/people/everyone");
  const everyone = within(await screen.findByRole("article", { name: "Everyone" }));
  await everyone.findByText("4 people now, and anyone you add later");
  const sharing = within(everyone.getByRole("region", { name: "Sharing" }));
  expect(sharing.getByRole("switch", { name: "Claude" })).not.toBeChecked();
  expect(sharing.getByRole("button", { name: "Skills: 1" })).toHaveTextContent("writing-plans");
});

test("removing a person shows the plan and needs their name typed; they leave the list", async () => {
  const { user } = await open("#/people/cleo");
  await user.click(await screen.findByRole("button", { name: "Remove Cleo" }));
  const remove = () => sheet().getByRole("button", { name: "Remove Cleo" });
  await waitFor(() => expect(sheet().getByText(/Cleo's folder goes/)).toBeInTheDocument());
  expect(remove()).toBeDisabled();
  await user.type(sheet().getByLabelText("Type Cleo to confirm"), "Cleo");
  await user.click(remove());
  await waitFor(() => expect(location.hash).toMatch(/#\/people$/), { timeout: 30_000 });
  await waitFor(() => expect(list().queryByRole("button", { name: /^Cleo\b/ })).toBeNull());
}, 60_000);

test("turning off their own Master asks first with the worker's words; Cancel leaves it on", async () => {
  const { user } = await open("#/people/ana");
  const master = () => screen.getByRole("switch", { name: "Their own Master" });
  await user.click(await screen.findByRole("switch", { name: "Their own Master" }));
  const ask = () => within(document.querySelector<HTMLElement>(".dialog--confirm")!);
  await waitFor(() => expect(ask().getByText(/Their Master stops and goes from their chats/)).toBeInTheDocument());
  await user.click(ask().getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(master()).toBeChecked());
  await user.click(master());
  await user.click(await waitFor(() => ask().getByRole("button", { name: "Turn off" })));
  await waitFor(() => expect(master()).not.toBeChecked());
});

test("renaming a person changes their name everywhere People shows it", async () => {
  const { user } = await open("#/people/ana");
  await user.click(await screen.findByRole("button", { name: "Rename" }));
  const field = await waitFor(() => sheet().getByLabelText("Name"));
  await user.clear(field);
  await user.type(field, "Anna");
  await user.click(sheet().getByRole("button", { name: "Rename" }));
  await waitFor(() => expect(rowOf("Anna")).toBeInTheDocument());
  await screen.findByRole("article", { name: "Anna" });
});

test("Claude's login source: pick Coordinator for Ana and it sticks; own agents and projects show only the menu", async () => {
  const sent = sentFrames(["sharing"]);
  const logins = () => [...sent].filter((f) => f.action === "login").map((f) => f.args);
  const { user } = await open("#/people/ana");
  const sharing = () => within(article("Ana")).getByRole("region", { name: "Sharing" });
  const claude = () => within(sharing()).getByTestId("share-claude");
  await waitFor(() => expect(within(claude()).getByRole("switch", { name: "Claude" })).toBeChecked());
  expect(claude()).toHaveTextContent("Login from");
  const menu = () => within(claude()).getByTestId("share-claude-login");
  expect(menu()).toHaveTextContent(/^This worker$/);
  await user.click(menu());
  const items = () => within(screen.getByRole("menu", { name: "Claude login" })).getAllByRole("menuitem");
  await waitFor(() => expect(items().map((el) => el.textContent)).toEqual(["This worker", "Coordinator", "Default (Coordinator)"]));
  // Re-picking the current one sends nothing.
  await user.click(items().find((el) => el.textContent === "This worker")!);
  await waitFor(() => expect(screen.queryByRole("menu", { name: "Claude login" })).toBeNull());
  await user.click(menu());
  await user.click(await waitFor(() => items().find((el) => el.textContent === "Coordinator")!));
  await waitFor(() => expect(menu()).toHaveTextContent(/^Coordinator$/));
  // The menu says where the login comes from; the row does not say it again.
  expect(claude()).not.toHaveTextContent("from the coordinator");
  expect(claude()).toHaveTextContent("Your login, through you");
  expect(logins()).toEqual([{ to: "person:ana", login: "coordinator" }]);
  await reloadApp();
  await waitFor(() => expect(within(article("Ana")).getByTestId("share-claude-login")).toHaveTextContent(/^Coordinator$/));

  // Her project has Claude from her: dimmed, no switch to turn, the menu its own.
  go("#/people/ana/pinebox");
  const pinebox = within(await screen.findByRole("article", { name: "pinebox sharing" }));
  await waitFor(() => expect(pinebox.getByTestId("share-claude")).toHaveTextContent("From Ana · Your login, through you"));
  expect(pinebox.getByRole("switch", { name: "Claude" })).toBeDisabled();
  expect(pinebox.getByTestId("share-claude-login")).toHaveTextContent(/^Default · Coordinator$/);

  // My sandbox project: Claude first, the menu where a switch would be; Codex and Google are grants.
  go("#/project/vendetta/sharing");
  const mineEl = await screen.findByRole("article", { name: "vendetta sharing" });
  const mine = within(mineEl);
  await waitFor(() => expect(within(mine.getByRole("region", { name: "Sharing" })).getAllByText((_, el) => !!el?.classList.contains("q-grow__title"))[0]).toHaveTextContent(/^Claude$/));
  expect(mine.getAllByRole("switch")).toHaveLength(2);
  expect(mine.queryByRole("switch", { name: "Claude" })).toBeNull();
  expect(mine.getByTestId("share-claude-login")).toHaveTextContent(/^Default · Coordinator$/);

  // Your agents here, after the people: the host's source.
  const host = within(screen.getByRole("region", { name: "Your agents here" }));
  expect(host.getByText("Agents this worker starts on its own host.")).toBeInTheDocument();
  await user.click(host.getByTestId("share-claude-login"));
  await user.click(await waitFor(() => within(screen.getByRole("menu", { name: "Claude login" })).getByRole("menuitem", { name: "Default (Coordinator)" })));
  await waitFor(() => expect(within(screen.getByRole("region", { name: "Your agents here" })).getByTestId("share-claude-login")).toHaveTextContent(/^Default · Coordinator$/));
  expect(logins().at(-1)).toEqual({ to: "host", login: "default" });
});

test("Codex and Google are grants of their own: off for Ana though she has Claude, on with their switch", async () => {
  const sent = sentFrames(["sharing"]);
  const { user } = await open("#/people/ana");
  const sharing = () => within(within(article("Ana")).getByRole("region", { name: "Sharing" }));
  await waitFor(() => expect(sharing().getByRole("switch", { name: "Claude" })).toBeChecked());
  const codex = () => sharing().getByRole("switch", { name: "Codex" });
  const agy = () => sharing().getByRole("switch", { name: "Antigravity" });
  expect(codex()).not.toBeChecked();
  expect(agy()).not.toBeChecked();
  await user.click(codex());
  await waitFor(() => expect(codex()).toBeChecked());
  await waitFor(() => expect(sharing().getByTestId("share-codex")).toHaveTextContent("Your ChatGPT login"));
  expect(agy()).not.toBeChecked();
  expect([...sent].filter((f) => f.action === "set").map((f) => f.args)).toEqual([{ to: "person:ana", what: "codex", on: true }]);
  await reloadApp();
  await waitFor(() => expect(within(article("Ana")).getByRole("switch", { name: "Codex" })).toBeChecked());
});

test("a device that is not the admin's sees what the admin gives, read-only, and no Add person", async () => {
  const { user } = await open("#/people", ["/features?admin=false"]);
  await waitFor(() => expect(rowOf("Georgi")).toBeInTheDocument());
  expect(screen.queryByRole("button", { name: "Add person" })).toBeNull();
  await user.click(rowOf("Georgi"));
  const georgi = await screen.findByRole("article", { name: "Georgi" });
  await waitFor(() => expect(all(".q-chip", georgi).some((el) => el.textContent?.includes("humanizer"))).toBe(true));
  expect(within(georgi).queryAllByRole("switch")).toHaveLength(0);
});
