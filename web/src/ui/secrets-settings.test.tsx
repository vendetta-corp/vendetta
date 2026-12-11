// The `settings` slot and the worker's Secrets page (docs/dev/plugin-ui.md,
// "Settings"; docs/dev/plugin-ui-secrets.md), against the mock's made-up
// secret_* data (mock/secrets.ts): Settings has a row per contribution with its
// badge, opening its page; the page's switches, asks, and row actions call the
// worker's actions with the arguments it published.
import { describe, expect, test } from "vitest";
import { all, go, mock, openApp, poll, screen, waitFor, within } from "../test/app";

const open = (route: string, width?: number, height?: number) => openApp(route, { width, height, before: () => mock("/secrets/reset") });

const actions = async () => JSON.parse(await mock("/secrets-actions")) as { action: string; args: Record<string, unknown> }[];
const secretsEl = () => screen.getByRole("main", { name: "Secrets" });
const secrets = () => within(secretsEl());
const entryEl = (title: string) => secrets().getByRole("listitem", { name: title });
const entry = (title: string) => within(entryEl(title));
const sectionEl = (title: string) => secrets().getByRole("region", { name: title });
const askEl = () => {
  const found = document.querySelector<HTMLElement>(".dialog--confirm");
  if (!found) throw new Error("no ask");
  return found;
};
const ask = () => within(askEl());
const settingsRow = (id: string) => {
  const found = document.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  if (!found) throw new Error(`no ${id}`);
  return found;
};

describe("the settings slot", () => {
  test("Settings lists Secrets after the app's own entries, with what waits there, and opens its page", async () => {
    const { user } = await open("#/settings");
    const row = () => settingsRow("settings-ui-vendetta-secrets");
    await waitFor(() => expect(row()).toHaveTextContent("Secrets"));
    await waitFor(() => expect(within(row()).getByLabelText("1 waiting")).toHaveTextContent(/^1$/));
    const labels = all(".settings > .panel").map((p) => p.getAttribute("aria-label") ?? p.querySelector("h2")?.textContent ?? "");
    expect(labels.indexOf("More settings")).toBeGreaterThan(labels.indexOf("Sharing"));
    expect(labels.indexOf("More settings")).toBeLessThan(labels.indexOf("Appearance"));
    await user.click(within(row()).getByRole("button", { name: "Open Secrets" }));
    await waitFor(() => expect(location.hash).toMatch(/#\/p\/vendetta\/secrets$/));
    await waitFor(() => secrets().getByRole("heading", { name: "Secrets", level: 1 }));
    await waitFor(() => secrets().getByText(/Config changes wait for you/));
    for (const title of ["Waiting for you", "Password managers", "Vaults agents see", "Saves without asking", "Without asking", "Grants", "Approve from", "Activity"]) {
      await waitFor(() => sectionEl(title));
    }
    expect(entry("Proton Pass").getByText(/Ready/)).toBeInTheDocument();
    const activity = () => sectionEl("Activity");
    const read = activity().querySelector(".ui-row")!;
    expect(read).toHaveTextContent("Read GitHub PAT");
    expect(read).toHaveTextContent("“Release notes”");
    expect(read).toHaveTextContent("“publish v1.2”");
    const denied = all(".ui-row", activity()).find((r) => r.textContent?.includes("Denied Personal email"));
    expect(denied).toHaveTextContent("denied");
    expect(activity()).not.toHaveTextContent("secrets_");
  });

  test("another plugin's settings row says whose it is; the worker's own does not", async () => {
    const { user } = await open("#/settings");
    await mock("/secrets/other");
    const other = () => settingsRow("settings-ui-backup-backups");
    await waitFor(() => expect(other()).toHaveTextContent("Backups"));
    expect(other()).toHaveTextContent("from backup");
    expect(settingsRow("settings-ui-vendetta-secrets")).not.toHaveTextContent("from");
    // Its page's ask has a multi-line field: it starts with the plugin's text, Enter adds a line, and the lines are sent.
    await user.click(within(other()).getByRole("button", { name: "Open Backups" }));
    await user.click(await screen.findByRole("button", { name: "Edit what to skip" }));
    const skipped = () => ask().getByRole("textbox", { name: "Skipped" }) as HTMLTextAreaElement;
    await waitFor(() => expect(skipped().value).toBe("node_modules\ntarget"));
    await user.type(skipped(), "{Enter}.cache{Enter}*.log");
    expect(askEl()).toBeInTheDocument();
    await user.click(ask().getByRole("button", { name: "Save" }));
    const sent = async () => (JSON.parse(await mock("/ui-actions")) as { plugin: string }[]).filter((call) => call.plugin === "backup");
    await poll(sent, (calls) => expect(calls).toEqual([{ plugin: "backup", page: "backups", node: "skip", choice: 0, context: { fields: { skip: "node_modules\ntarget\n.cache\n*.log" } } }]));
  });

  test("a vault's switch calls agents_see with the vault; config's is locked, saying so", async () => {
    const { user } = await open("#/p/vendetta/secrets");
    const vaults = () => within(sectionEl("Vaults agents see"));
    const personal = () => within(vaults().getByRole("listitem", { name: "Personal" })).getByRole("switch");
    await waitFor(() => expect(personal()).not.toBeChecked());
    await user.click(personal());
    await waitFor(() => expect(personal()).toBeChecked());
    expect(await actions()).toContainEqual({ action: "agents_see", args: { scheme: "pass", vault: "v-personal", name: "Personal", on: true } });
    const config = () => within(vaults().getByRole("listitem", { name: "Vendetta" }));
    expect(config().getByText(/in config/)).toBeInTheDocument();
    expect(config().getByRole("switch")).toBeDisabled();
    await waitFor(() => within(sectionEl("Saves without asking")).getByRole("listitem", { name: "Personal" }));
  });

  test("YOLO asks first, then turns on; off needs no question", async () => {
    const { user } = await open("#/p/vendetta/secrets");
    const yolo = () => entry("YOLO").getByRole("switch");
    await user.click(await waitFor(() => yolo()));
    await waitFor(() => expect(askEl()).toHaveTextContent("Turn on YOLO?"));
    await user.click(ask().getByRole("button", { name: "Cancel" }));
    expect(yolo()).not.toBeChecked();
    expect(await actions()).toEqual([]);
    await user.click(yolo());
    await user.click(await waitFor(() => ask().getByRole("button", { name: "Turn on YOLO" })));
    await waitFor(() => expect(yolo()).toBeChecked());
    await waitFor(() => expect(yolo()).toBeEnabled());
    await user.click(yolo());
    expect(document.querySelector(".dialog--confirm")).toBeNull();
    await waitFor(() => expect(yolo()).not.toBeChecked());
    await poll(actions, (calls) =>
      expect(calls).toEqual([
        { action: "yolo", args: { on: true } },
        { action: "yolo", args: { on: false } },
      ]),
    );
  });

  test("a grant says when it ends: a time the app words, this call, or until revoked", async () => {
    await open("#/p/vendetta/secrets");
    await waitFor(() => expect(entryEl("Cloudflare deploy · password").querySelector(".entry__spans")?.textContent?.trim()).toMatch(/^until\s?.*\d/));
    expect(entry("Postgres admin · password").getByText(/this call/)).toBeInTheDocument();
    expect(entry("GitHub PAT · password").getByText(/until revoked/)).toBeInTheDocument();
  });

  test("Revoke and Remove ask, then call with the row's arguments; config's entries have no Remove", async () => {
    const { user } = await open("#/p/vendetta/secrets");
    await user.click(await waitFor(() => entry("GitHub PAT · password").getByRole("button", { name: "Revoke GitHub PAT · password" })));
    await user.click(await waitFor(() => ask().getByRole("button", { name: "Revoke" })));
    await waitFor(() => expect(secrets().queryByRole("listitem", { name: "GitHub PAT · password" })).toBeNull());
    await user.click(entry("npm token").getByRole("button", { name: "Remove npm token" }));
    await user.click(await waitFor(() => ask().getByRole("button", { name: "Remove" })));
    await waitFor(() => expect(secrets().queryByRole("listitem", { name: "npm token" })).toBeNull());
    expect(entry("Telegram bot").getByText(/in config/)).toBeInTheDocument();
    expect(entry("Telegram bot").queryAllByRole("button")).toHaveLength(0);
    expect(await actions()).toEqual([
      { action: "revoke", args: { grant: "g-1" } },
      { action: "allow_remove", args: { item: "pass://Agents/npm token", projects: ["vendetta"] } },
    ]);
  });

  test("Confirm applies the config change: the section goes, and Settings' count with it", async () => {
    const { user } = await open("#/p/vendetta/secrets");
    await user.click(await waitFor(() => secrets().getByRole("button", { name: "Confirm" })));
    await waitFor(() => expect(askEl()).toHaveTextContent("Confirm config.toml?"));
    await user.click(ask().getByRole("button", { name: "Confirm" }));
    await waitFor(() => expect(secrets().queryByRole("region", { name: "Waiting for you" })).toBeNull());
    expect(await actions()).toEqual([{ action: "confirm", args: { hash: "h-1" } }]);
    go("#/settings");
    await waitFor(() => settingsRow("settings-ui-vendetta-secrets"));
    expect(within(settingsRow("settings-ui-vendetta-secrets")).queryByLabelText(/waiting/)).toBeNull();
  });

  test("Telegram and Discord approvals switch from Settings", async () => {
    const { user } = await open("#/p/vendetta/secrets");
    const discord = () => entry("Discord").getByRole("switch");
    await user.click(await waitFor(() => discord()));
    await waitFor(() => expect(discord()).toBeChecked());
    expect(await actions()).toEqual([{ action: "approvals", args: { platform: "discord", on: true } }]);
  });

  test("a joined worker's rows say where each value comes from, with Override here and Reset to shared", async () => {
    const { user } = await open("#/p/vendetta/secrets", undefined, undefined);
    await mock("/secrets/shared");
    // Telegram from the coordinator, Discord set here over a shared value, YOLO the default: said after the status, the default not at all.
    await waitFor(() => expect(entryEl("Telegram").querySelector(".entry__source")).toHaveTextContent(/^From coordinator$/), { timeout: 5000 });
    expect(entryEl("Discord").querySelector(".entry__source")).toHaveTextContent(/^Set here$/);
    expect(entryEl("YOLO").querySelector(".entry__source")).toBeNull();
    expect(entry("YOLO").queryByRole("button", { name: /Override here|Reset to shared/ })).toBeNull();
    expect(entry("Discord").queryByRole("button", { name: "Override here" })).toBeNull();
    await user.click(entry("Telegram").getByRole("button", { name: "Override here" }));
    await waitFor(() => expect(entryEl("Telegram").querySelector(".entry__source")).toHaveTextContent(/^Set here$/), { timeout: 5000 });
    await waitFor(() => expect(entry("Discord").getByRole("button", { name: "Reset to shared" })).toBeEnabled());
    await user.click(entry("Discord").getByRole("button", { name: "Reset to shared" }));
    await waitFor(() => expect(entryEl("Discord").querySelector(".entry__source")).toHaveTextContent(/^From coordinator$/), { timeout: 5000 });
    // The shared value applies again: Discord's own "off" gives way to the coordinator's "on".
    await waitFor(() => expect(entry("Discord").getByRole("switch")).toBeChecked());
    // A flip needs nothing new: the worker's own config takes it, and the row says so.
    // Once Reset's call has ended: the row takes no flip while it runs.
    await waitFor(() => expect(entry("Discord").getByRole("switch")).toBeEnabled());
    await user.click(entry("Discord").getByRole("switch"));
    await waitFor(() => expect(entryEl("Discord").querySelector(".entry__source")).toHaveTextContent(/^Set here$/), { timeout: 5000 });
    expect(await actions()).toEqual([
      { action: "override_here", args: { key: "plugins.telegram.secret_approvals" } },
      { action: "reset_to_shared", args: { key: "plugins.discord.secret_approvals" } },
      { action: "approvals", args: { platform: "discord", on: false } },
    ]);
  });

  test("no password manager: the section says so", async () => {
    await open("#/p/vendetta/secrets");
    await waitFor(() => sectionEl("Vaults agents see"));
    await mock("/secrets/provider?state=none");
    await waitFor(() => secrets().getByText("No password manager"));
    expect(secrets().queryByRole("region", { name: "Vaults agents see" })).toBeNull();
  });

  test("on a phone, the page goes back to Settings", async () => {
    const { user } = await open("#/p/vendetta/secrets", 390, 844);
    await waitFor(() => sectionEl("Grants"));
    await user.click(screen.getByRole("link", { name: "Settings" }));
    await waitFor(() => expect(location.hash).toMatch(/#\/settings$/));
    await waitFor(() => settingsRow("settings-ui-vendetta-secrets"));
  });
});
