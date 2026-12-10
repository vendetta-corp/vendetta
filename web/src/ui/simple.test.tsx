// Simple mode, the default on every device: chats by project, a project and a first message
// for a new agent, and none of models, managers, history, the overview, tasks, or schedules.
// At iPhone size and on a desktop. Whether every project's name shows whole is layout: left out.
import { describe, expect, test } from "vitest";
import { agentsSent, all, go, mock, openApp, recordId, reloadApp, row, screen, waitFor, within } from "../test/app";

const sizes = [
  { name: "phone", width: 390, height: 844 },
  { name: "desktop", width: 1280, height: 800 },
];

const sidebar = () => document.querySelector<HTMLElement>(".sidebar")!;
const menuLabels = () => screen.getAllByRole("menuitem").map((el) => (el.textContent ?? "").split("\n")[0].trim());
const menuHas = (label: string) => screen.queryAllByRole("menuitem").some((el) => el.textContent?.startsWith(label));
const openDialog = () => all("dialog[open]").at(-1)!;

for (const size of sizes) {
  describe(size.name, () => {
    const phone = size.name === "phone";
    /** Opens the app in Simple, as a fresh device is, after the mock paths in `setup`. */
    const open = (route = "#/", setup: string[] = []) =>
      openApp(route, { width: size.width, height: size.height, prefs: { simple: "true" }, before: async () => { for (const path of setup) await mock(path); } });
    /** The project's Sandbox sheet: on a phone, from its Project actions menu. */
    const sandboxSheet = async (user: Awaited<ReturnType<typeof open>>["user"]) => {
      if (phone) {
        await user.click(await screen.findByRole("button", { name: "Project actions" }));
        await user.click(await screen.findByRole("menuitem", { name: "Sandbox…" }));
      } else await user.click(await screen.findByRole("button", { name: "Sandbox…" }));
      return () => within(openDialog());
    };

    test(`home is chats by project, nothing else (${size.name})`, async () => {
      await open("#/", ["/sharing?on"]);
      const home = within(sidebar());
      await home.findByRole("region", { name: "vendetta" });
      for (const gone of ["Chats", "History"]) expect(home.queryByRole("radio", { name: gone })).toBeNull();
      expect(home.queryByRole("radiogroup", { name: "Layout" })).toBeNull();
      expect(home.queryByRole("button", { name: /Overview|Tasks|Schedules|Calendar/ })).toBeNull();
      expect(home.queryByRole("button", { name: "Select agents" })).toBeNull();
      // A manager's members are chats of their own in their project: no team tags or nesting.
      expect(all(".row--member, .team-tag--manager, .manager-mark", sidebar())).toHaveLength(0);
      expect(home.queryByText("Manager", { exact: true })).toBeNull();
      // A chat in a stopped sandbox looks like any other: its sandbox is not said to be stopped.
      const watering = await waitFor(() => row("Watering plan"));
      expect(watering).not.toHaveTextContent(/stopped|Ended|Exited/);
      expect(watering.querySelector(".q-mark")).not.toHaveClass("is-dim");
      // A sandbox project always wears its sandbox's mark; its state is named only when not running.
      const groceries = await waitFor(() => home.getByRole("region", { name: "groceries" }).querySelector<HTMLElement>(".project")!);
      expect(within(groceries).getByRole("img", { name: "Sandbox groceries" })).toBeInTheDocument();
      expect(groceries).not.toHaveTextContent("running");
      const garden = home.getByRole("region", { name: "garden" }).querySelector<HTMLElement>(".project")!;
      expect(within(garden).getByRole("img", { name: /^Sandbox garden/ })).toBeInTheDocument();
      expect(garden).toHaveTextContent("stopped");
    });

    test(`a worker an install left on its old build asks for a restart over the chats (${size.name})`, async () => {
      const { user } = await open("#/", ["/ui?replaced=1"]);
      const banner = () => screen.queryAllByRole("status").find((el) => el.textContent?.includes("Restart the worker: it runs the old build"));
      await waitFor(() => expect(banner()).toBeDefined());
      await user.click(banner()!);
      expect(await screen.findByRole("dialog", { name: "Restart the worker" })).toHaveTextContent("systemctl --user restart vendetta-notify");
      await user.keyboard("{Escape}");
      // Restarted: the server's next features take it away, with no reconnect.
      await mock("/ui?replaced=0");
      await waitFor(() => expect(banner()).toBeUndefined());
    });

    test(`a chat whose agent is not running looks like any other, opens, and takes a message (${size.name})`, async () => {
      const { user } = await open();
      const asleep = await waitFor(() => row("Health check"));
      const ready = row("Checkout copy");
      // No "Ended" or "Exited", and the same mark as a ready agent's.
      expect(asleep).not.toHaveTextContent(/Ended|Exited/);
      expect(asleep.querySelector(".row__subtitle")).toHaveTextContent(/^All nodes are healthy/);
      const mark = (el: HTMLElement) => { const m = el.querySelector(".q-mark")!; return m.className + "|" + m.innerHTML; };
      expect(mark(asleep)).toBe(mark(ready));
      // No auto-delete countdown, no counts, and a running sandbox is not named in its header.
      expect(all(".deletes-in", sidebar())).toHaveLength(0);
      expect(all(".project__counts", sidebar())).toHaveLength(0);
      // Its menu has no Stop while it does not work; Delete stays.
      await user.click(within(asleep).getByRole("button", { name: "Actions for Health check" }));
      await screen.findAllByRole("menuitem");
      expect(menuHas("Delete agent and chat")).toBe(true);
      expect(menuHas("Stop agent")).toBe(false);
      await user.keyboard("{Escape}");
      await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
      // A tap opens it, with nothing to confirm.
      await user.click(asleep.querySelector<HTMLElement>(".row__link")!);
      await waitFor(() => expect(location.hash).toMatch(/#\/topic\/t8/));
      expect(screen.queryByRole("dialog")).toBeNull();
      const chatEl = await screen.findByRole("main", { name: "Health check" });
      const chat = within(chatEl);
      expect(chatEl.querySelector(".chat__state")).toBeNull();
      await user.click(chat.getAllByRole("button", { name: "More" })[0]);
      await screen.findAllByRole("menuitem");
      expect(menuHas("Stop agent")).toBe(false);
      await user.keyboard("{Escape}");
      // Writing to it resumes it quietly: Starting…, then the reply.
      await user.type(chat.getByRole("textbox", { name: "Message" }), "Are the nodes still healthy?{Enter}");
      await waitFor(() => expect(chatEl.querySelector(".working__label")).toHaveTextContent("Starting…"));
      await waitFor(() => expect(all(".message--agent", chatEl).some((m) => m.textContent?.includes("Here is my answer to Are the nodes still healthy?"))).toBe(true), { timeout: 15_000 });
      await waitFor(() => expect(chatEl.querySelector(".working")).toBeNull());
    });

    test(`writing to a chat in a stopped sandbox starts it and answers (${size.name})`, async () => {
      const { user } = await open("#/topic/t10", ["/sharing?on"]);
      const chatEl = await screen.findByRole("main", { name: "Watering plan" });
      expect(chatEl.querySelector(".chat__head")).not.toHaveTextContent(/stopped|Exited/);
      await user.type(within(chatEl).getByRole("textbox", { name: "Message" }), "Water the tomatoes?{Enter}");
      await waitFor(() => expect(chatEl.querySelector(".working__label")).toHaveTextContent("Starting…"));
      await waitFor(() => expect(all(".message--agent", chatEl).some((m) => m.textContent?.includes("Here is my answer to Water the tomatoes?"))).toBe(true), { timeout: 15_000 });
      const mine = all(".message--owner", chatEl).find((m) => m.textContent?.includes("Water the tomatoes?"))!;
      await waitFor(() => expect(within(mine).queryByRole("status")).toBeNull());
    });

    test(`a refused send says why in the worker's words (${size.name})`, async () => {
      const { user } = await open("#/topic/t8");
      const why = "This conversation's project was removed; delete it or start a new chat";
      await mock(`/fail?request=prompt&message=${encodeURIComponent(why)}`);
      const chatEl = await screen.findByRole("main", { name: "Health check" });
      await user.type(within(chatEl).getByRole("textbox", { name: "Message" }), "Are you there?{Enter}");
      const mine = () => all(".message--owner", chatEl).find((m) => m.textContent?.includes("Are you there?"))!;
      await waitFor(() => expect(within(mine()).getByRole("status")).toHaveTextContent(`Not sent: ${why}`));
      // Nothing starts.
      expect(chatEl.querySelector(".working")).toBeNull();
    });

    test(`New agent asks only for a project and what to do (${size.name})`, async () => {
      const creates = agentsSent("create");
      const { user } = await open();
      await user.click(screen.getAllByRole("button", { name: "New agent" })[0]);
      const dialog = await screen.findByRole("dialog", { name: "New chat" });
      const chat = within(dialog);
      // No provider, model, effort, or type: the project and the message.
      expect(chat.queryByRole("group", { name: "Agent" })).toBeNull();
      for (const gone of ["Provider", "Model", "Effort", "Manager"]) expect(chat.queryByText(gone, { exact: true })).toBeNull();
      expect(chat.getByRole("textbox", { name: "First message" })).toBeInTheDocument();
      // Its projects, their folders left out, end with a way to make a new one.
      await user.click(chat.getByRole("button", { name: /^Project: / }));
      await chat.findByRole("option", { name: /^acme-art\.shop/ });
      expect(chat.queryByText("~/projects/acme-art.shop")).toBeNull();
      await user.click(chat.getByRole("button", { name: "New project…" }));
      const made = await screen.findByRole("dialog", { name: "New project" });
      expect(within(made).getByRole("textbox", { name: "Project name" })).toBeInTheDocument();
      await user.click(within(made).getByRole("button", { name: "Cancel" }));
      await waitFor(() => expect(screen.queryByRole("dialog", { name: "New project" })).toBeNull());
      await user.click(chat.getByRole("button", { name: /^Project: / }));
      await user.click(await chat.findByRole("option", { name: /^acme-art\.shop/ }));
      await waitFor(() => expect(chat.queryByRole("listbox", { name: "Projects" })).toBeNull());
      await user.type(chat.getByRole("textbox", { name: "First message" }), "Tidy the checkout copy");
      await user.click(chat.getByRole("button", { name: "Start in acme-art.shop" }));
      await waitFor(() => expect(creates[0]).toMatchObject({ project_id: recordId("acme-art.shop"), prompt: "Tidy the checkout copy" }));
      expect(creates[0]).not.toHaveProperty("provider");
      expect(creates[0]).not.toHaveProperty("model");
    });

    test(`a running chat shows messages, not tools or thinking; Stop, no Queue (${size.name})`, async () => {
      const { user } = await open("#/topic/t1");
      const chatEl = await screen.findByRole("main", { name: "Web client parity" });
      const chat = within(chatEl);
      await waitFor(() => expect(chatEl.querySelector(".message")).not.toBeNull());
      expect(chatEl.querySelector(".tool-line")).toBeNull();
      // The working line says how long the turn has run.
      await waitFor(() => expect(chatEl.querySelector(".working__elapsed")?.textContent).toMatch(/^(\d+s|\d+m \d+s|\d+h \d+m)$/));
      expect(chatEl.querySelector(".message--thinking, .is-thinking")).toBeNull();
      const composer = () => within(chatEl.querySelector<HTMLElement>(".composer")!);
      expect(composer().getByRole("button", { name: "Stop" })).toBeInTheDocument();
      await user.type(chat.getAllByRole("textbox")[0], "And the footer");
      // Typed, the one button is Send, with no Queue in Simple and no hidden menu; Stop is in the chat's menu.
      await waitFor(() => expect(composer().queryByRole("button", { name: "Stop" })).toBeNull());
      expect(chat.queryByRole("button", { name: "Queue for after this turn" })).toBeNull();
      await user.pointer({ keys: "[MouseRight]", target: chat.getByRole("button", { name: "Send" }) });
      expect(screen.queryAllByRole("menuitem")).toHaveLength(0);
      await user.click(chat.getAllByRole("button", { name: "More" })[0]);
      await screen.findAllByRole("menuitem");
      const labels = menuLabels();
      expect(labels.some((l) => l.startsWith("Search in chat"))).toBe(true);
      // It works: Stop is there, as in the composer.
      expect(labels.some((l) => l.startsWith("Stop agent"))).toBe(true);
      for (const gone of ["Interrupt", "Voice mode", "Usage & Context", "View terminal", "Change picture…", "Keep", "Team model & effort…", "Remove from manager", "Refresh", "Show in-between responses"])
        expect(screen.queryByRole("menuitem", { name: gone })).toBeNull();
    });

    test(`Stop leaves "Interrupted" under the turn, there after a reload too (${size.name})`, async () => {
      const { user } = await open("#/topic/t1");
      const chatEl = await screen.findByRole("main", { name: "Web client parity" });
      await user.click(within(chatEl).getByRole("button", { name: "Stop" }));
      const marks = () => screen.queryAllByRole("status").filter((el) => el.closest("main") && el.textContent?.includes("Interrupted"));
      await waitFor(() => expect(marks()).toHaveLength(1));
      await reloadApp();
      await screen.findByRole("main", { name: "Web client parity" });
      await waitFor(() => expect(marks()).toHaveLength(1));
    });

    test(`New project is a name, or a Git URL (${size.name})`, async () => {
      const { user } = await open("#/", ["/sharing?on"]);
      await user.click(within(sidebar()).getAllByRole("button", { name: "More" })[0]);
      await user.click(await screen.findByRole("menuitem", { name: "New project" }));
      const sheet = () => within(openDialog());
      await waitFor(() => expect(sheet().getByRole("textbox", { name: "Project name" })).toBeInTheDocument());
      expect(sheet().queryByRole("radio", { name: "Existing folder" })).toBeNull();
      expect(sheet().queryByText("Whose", { exact: true })).toBeNull();
      await user.click(sheet().getByRole("button", { name: "Copy from a Git URL instead" }));
      await waitFor(() => expect(sheet().getByRole("textbox", { name: /URL/ })).toBeInTheDocument());
    });

    test(`a failed clone says so plainly, its log behind Details (${size.name})`, async () => {
      const { user } = await open("#/", ["/sharing?on", "/sharing/job-fail?step=clone"]);
      await user.click(within(sidebar()).getAllByRole("button", { name: "More" })[0]);
      await user.click(await screen.findByRole("menuitem", { name: "New project" }));
      const sheet = () => within(openDialog());
      await user.click(await waitFor(() => sheet().getByRole("button", { name: "Copy from a Git URL instead" })));
      await user.type(await waitFor(() => sheet().getByRole("textbox", { name: /URL/ })), "https://git.example.com/me/nowhere.git");
      await user.click(sheet().getByRole("button", { name: "Create" }));
      await waitFor(() => expect(sheet().getByText("That repository wasn't found, or you can't reach it.")).toBeInTheDocument(), { timeout: 15_000 });
      const log = () => openDialog().querySelector(".job__error")!;
      expect(log()).not.toBeVisible();
      await user.click(sheet().getByText("Details", { exact: true }));
      await waitFor(() => expect(log()).toHaveTextContent("not found"));
    });

    test(`the Sandbox sheet is its state, Start or Stop, and Remove (${size.name})`, async () => {
      const { user } = await open("#/project/groceries", ["/sharing?on"]);
      const main = within(await screen.findByRole("main", { name: "groceries" }));
      expect(main.queryByRole("link", { name: /Tasks|Schedules/ })).toBeNull();
      const sheet = await sandboxSheet(user);
      await waitFor(() => expect(sheet().getByRole("button", { name: "Remove project" })).toBeInTheDocument());
      expect(sheet().getAllByRole("button", { name: /Stop|Start/ }).length).toBeGreaterThan(0);
      for (const gone of ["Fetch", "Repository", "Began", "Memory"]) expect(sheet().queryByText(gone, { exact: true })).toBeNull();
    });

    test(`Remove project says first what would be lost (${size.name})`, async () => {
      const { user } = await open("#/project/garden", ["/sharing?on"]);
      const sheet = await sandboxSheet(user);
      await user.click(await waitFor(() => sheet().getByRole("button", { name: "Remove project" })));
      const remove = () => within(screen.getByRole("dialog", { name: /Remove garden/ }));
      await waitFor(() => expect(remove().getAllByRole("alert").some((el) => el.textContent?.includes("aren't pushed anywhere and will be lost"))).toBe(true));
      expect(remove().getByText("Its folder /home/georgi/projects/garden, which Vendetta made")).toBeInTheDocument();
      await user.click(remove().getByRole("button", { name: "Cancel" }));
    });

    test(`Update the sandbox asks "Update {name}?" in plain words (${size.name})`, async () => {
      const { user } = await open("#/project/garden", ["/sharing?on"]);
      const sheet = await sandboxSheet(user);
      await user.click(await waitFor(() => sheet().getByRole("button", { name: "Update the sandbox" })));
      const confirm = await screen.findByRole("dialog", { name: "Update garden?" });
      expect(confirm).toHaveTextContent("It starts again with the new version, keeping its conversations and files.");
      expect(confirm).not.toHaveTextContent(/recreate/i);
      expect(within(confirm).getByRole("button", { name: "Update" })).toBeInTheDocument();
      await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
    });

    test(`an Advanced screen by link says so and offers the switch (${size.name})`, async () => {
      const { user } = await open("#/tasks");
      await screen.findByText("This is in Advanced mode.");
      await user.click(screen.getByRole("button", { name: "Switch to Advanced" }));
      await waitFor(() => expect(screen.queryByText("This is in Advanced mode.")).toBeNull());
    });

    test(`Settings' first switch brings Advanced back, and it holds after a reload (${size.name})`, async () => {
      const { user } = await open("#/settings");
      const toggle = await screen.findByRole("switch", { name: "Advanced" });
      expect(toggle).not.toBeChecked();
      expect(screen.queryByRole("switch", { name: "Show thinking" })).toBeNull();
      await user.click(toggle);
      await screen.findByRole("switch", { name: "Show thinking" });
      await reloadApp();
      await waitFor(() => expect(screen.getByRole("switch", { name: "Advanced" })).toBeChecked());
      go("#/");
      await waitFor(() => expect(within(sidebar()).getByRole("radio", { name: "History" })).toBeInTheDocument());
    });
  });
}
